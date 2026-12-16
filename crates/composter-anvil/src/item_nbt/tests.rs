use std::sync::Arc;

use composter_nbt::{Compound, Tag};
use composter_world::{Enchantment, ItemMeta, ItemStack};

use super::*;

fn item(name: &str) -> u32 {
    composter_data::items::id(name).unwrap_or_else(|| panic!("no item {name}"))
}

fn rich_stack() -> ItemStack {
    let sword = item("minecraft:diamond_sword");
    ItemStack {
        item: sword,
        count: 1,
        damage: 17,
        meta: Some(Arc::new(ItemMeta {
            custom_name_component: None,
            custom_name: Some("Excalibur".to_string()),
            lore: vec!["first".to_string(), "second line".to_string()],
            enchantments: vec![
                Enchantment {
                    id: composter_data::enchantments::id("minecraft:sharpness").unwrap() as u16,
                    level: 5,
                },
                Enchantment {
                    id: composter_data::enchantments::id("minecraft:unbreaking").unwrap() as u16,
                    level: 3,
                },
            ],
            stored_enchantments: Vec::new(),
            repair_cost: 0,
            unbreakable: true,
            container: None,
            disk_components: None,
        })),
    }
}

fn decode(c: &Compound) -> Result<Decoded, String> {
    decode_compound(c)
}

#[test]
fn portable_shulker_native_component_keeps_sparse_slots() {
    let mut contents = vec![None; 27];
    contents[26] = Some(rich_stack());
    let mut shulker = ItemStack::new(item("minecraft:blue_shulker_box"), 1);
    shulker.meta = Some(Arc::new(ItemMeta {
        container: Some(contents.clone().into()),
        ..ItemMeta::default()
    }));
    let encoded = encode_stack(&shulker, None).unwrap();
    let components = encoded.get("components").unwrap().as_compound().unwrap();
    let Tag::List(entries) = components.get("minecraft:container").unwrap() else {
        panic!("expected native container component");
    };
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].as_compound().unwrap().get_i32("slot"), Some(26));
    assert_eq!(decode(&encoded).unwrap(), Decoded::Stack(shulker));
}

#[test]
fn every_modelled_field_round_trips() {
    let stack = rich_stack();
    let tag = encode_stack(&stack, None).unwrap();
    assert_eq!(decode(&tag), Ok(Decoded::Stack(stack)));
    let plain = ItemStack::new(item("minecraft:cobblestone"), 64);
    let tag = encode_stack(&plain, None).unwrap();
    assert!(tag.get("components").is_none());
    assert_eq!(decode(&tag), Ok(Decoded::Stack(plain)));
}

#[test]
fn written_form_is_the_vanilla_one() {
    let tag = encode_stack(&rich_stack(), None).unwrap();
    assert_eq!(tag.get_str("id"), Some("minecraft:diamond_sword"));
    assert_eq!(tag.get("count"), Some(&Tag::Int(1)));
    let Some(Tag::Compound(c)) = tag.get("components") else {
        panic!("no components");
    };
    assert_eq!(c.get("minecraft:damage"), Some(&Tag::Int(17)));
    // A literal text component without style is a plain string.
    assert_eq!(
        c.get("minecraft:custom_name"),
        Some(&Tag::String("Excalibur".to_string()))
    );
    assert_eq!(
        c.get("minecraft:lore"),
        Some(&Tag::List(vec![
            Tag::String("first".to_string()),
            Tag::String("second line".to_string())
        ]))
    );
    let Some(Tag::Compound(e)) = c.get("minecraft:enchantments") else {
        panic!("no enchantments");
    };
    assert_eq!(e.get("minecraft:sharpness"), Some(&Tag::Int(5)));
    assert_eq!(
        c.get("minecraft:unbreakable"),
        Some(&Tag::Compound(Compound::new()))
    );
}

#[test]
fn text_components_are_flattened() {
    let rich = Tag::Compound(Compound::new().with("text", "Hello ").with(
        "extra",
        Tag::List(vec![
            Tag::Compound(Compound::new().with("text", "bold").with("bold", true)),
            Tag::String(" world".to_string()),
        ]),
    ));
    assert_eq!(flatten_text(&rich), "Hello bold world");
    let list = Tag::List(vec![Tag::String("a".into()), Tag::String("b".into())]);
    assert_eq!(flatten_text(&list), "ab");
    let translated = Tag::Compound(Compound::new().with("translate", "block.minecraft.chest"));
    assert_eq!(flatten_text(&translated), "block.minecraft.chest");
    let with_fallback = Tag::Compound(
        Compound::new()
            .with("translate", "x.y")
            .with("fallback", "Fallback"),
    );
    assert_eq!(flatten_text(&with_fallback), "Fallback");
    // Deeply nested "extra" chains stop instead of recursing without bound.
    let mut nested = Tag::Compound(Compound::new().with("text", "deep"));
    for _ in 0..500 {
        nested = Tag::Compound(
            Compound::new()
                .with("text", "x")
                .with("extra", Tag::List(vec![nested])),
        );
    }
    let _ = flatten_text(&nested);
    // A very long name is capped.
    assert!(
        flatten_text(&Tag::String("é".repeat(100_000)))
            .chars()
            .count()
            <= 8192
    );
}

#[test]
fn unknown_components_and_removal_markers_follow_the_stack() {
    let mut c = encode_stack(&ItemStack::new(item("minecraft:stick"), 3), None).unwrap();
    c.insert(
        "components",
        Compound::new()
            .with("minecraft:custom_data", Compound::new().with("a", 1i32))
            .with("minecraft:rarity", "epic")
            .with("!minecraft:lore", Compound::new())
            .with("minecraft:custom_name", "Named"),
    );
    let Ok(Decoded::Stack(mut s)) = decode(&c) else {
        panic!("not decoded");
    };
    assert_eq!(
        s.meta.as_ref().unwrap().custom_name.as_deref(),
        Some("Named")
    );
    s.count = 2;
    let saved = encode_slot_list(&[(17, &s)], &Default::default());
    let Tag::List(slots) = saved else { panic!() };
    let saved = slots[0].as_compound().unwrap();
    assert_eq!(saved.get("Slot"), Some(&Tag::Byte(17)));
    assert_eq!(saved.get("count"), Some(&Tag::Int(2)));
    assert_eq!(saved.get("components"), c.get("components"));
}

#[test]
fn unchanged_stacks_keep_their_original_compound() {
    let stack = ItemStack::new(item("minecraft:stick"), 3);
    let mut original = encode_stack(&stack, None).unwrap();
    original.insert(
        "components",
        Compound::new().with("minecraft:custom_data", Compound::new().with("a", 1i32)),
    );
    // A previous slot does not supply another item's opaque data.
    assert!(
        encode_stack(&stack, Some(&original))
            .unwrap()
            .get("components")
            .is_none()
    );
    let Ok(Decoded::Stack(mut stack)) = decode(&original) else {
        panic!()
    };
    assert_eq!(
        encode_stack(&stack, Some(&original)),
        Some(original.clone())
    );
    stack.count = 4;
    let fresh = encode_stack(&stack, None).unwrap();
    assert_eq!(fresh.get("components"), original.get("components"));
}

#[test]
fn invalid_stacks_are_rejected_with_a_reason_not_a_panic() {
    let ok = |c: Compound| decode(&c);
    assert!(
        ok(Compound::new()
            .with("id", "minecraft:no_such_item")
            .with("count", 1i32))
        .is_err()
    );
    assert!(
        ok(Compound::new()
            .with("id", "minecraft:stick")
            .with("count", 100i32))
        .is_err()
    );
    assert!(
        ok(Compound::new()
            .with("id", "minecraft:stick")
            .with("count", -5i32))
        .is_err()
    );
    assert!(
        ok(Compound::new()
            .with("id", "minecraft:stick")
            .with("count", i32::MAX))
        .is_err()
    );
    assert!(
        ok(Compound::new()
            .with("id", "minecraft:stick")
            .with("count", "many"))
        .is_err()
    );
    assert!(ok(Compound::new().with("id", 5i32)).is_err());
    assert!(ok(Compound::new().with("count", 5i32)).is_err());
    assert!(
        ok(Compound::new()
            .with("id", "minecraft:stick")
            .with("components", Tag::Int(1)))
        .is_err()
    );
    assert_eq!(ok(Compound::new()), Ok(Decoded::Empty));
    assert_eq!(
        ok(Compound::new()
            .with("id", "minecraft:air")
            .with("count", 1i32)),
        Ok(Decoded::Empty)
    );
    assert_eq!(
        ok(Compound::new()
            .with("id", "minecraft:stick")
            .with("count", 0i32)),
        Ok(Decoded::Empty)
    );
    assert!(decode_stack(&Tag::Int(3)).is_err());
    // Missing count means 1.
    assert_eq!(
        ok(Compound::new().with("id", "stick")),
        Ok(Decoded::Stack(ItemStack::new(item("minecraft:stick"), 1)))
    );
}

#[test]
fn damage_is_clamped_and_dropped_for_undamageable_items() {
    let max = composter_data::items::max_damage(item("minecraft:diamond_sword"));
    let c = Compound::new()
        .with("id", "minecraft:diamond_sword")
        .with("count", 1i32)
        .with(
            "components",
            Compound::new().with("minecraft:damage", i32::MAX),
        );
    let Ok(Decoded::Stack(s)) = decode(&c) else {
        panic!()
    };
    assert_eq!(s.damage, max);
    let c = Compound::new()
        .with("id", "minecraft:stick")
        .with("count", 1i32)
        .with("components", Compound::new().with("minecraft:damage", 5i32));
    let Ok(Decoded::Stack(s)) = decode(&c) else {
        panic!()
    };
    assert_eq!(s.damage, 0);
}

#[test]
fn slot_lists_skip_bad_entries_and_never_panic() {
    let entry = |slot: Tag, id: &str, count: i32| {
        let mut c = Compound::new().with("id", id).with("count", count);
        c.insert("Slot", slot);
        Tag::Compound(c)
    };
    let list = Tag::List(vec![
        entry(Tag::Byte(0), "minecraft:stick", 2),
        entry(Tag::Byte(-1), "minecraft:stick", 2),
        entry(Tag::Byte(27), "minecraft:stick", 2),
        entry(Tag::Int(i32::MIN), "minecraft:stick", 2),
        entry(Tag::Byte(5), "minecraft:bogus", 2),
        entry(Tag::Byte(6), "minecraft:stick", 9999),
        Tag::Int(7),
        entry(Tag::Byte(26), "minecraft:stick", 7),
        entry(Tag::Byte(0), "minecraft:apple", 9),
    ]);
    let mut report = LoadReport::default();
    let slots = decode_slot_list(Some(&list), 27, &mut report);
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0].0, 0);
    assert_eq!(slots[0].1.item, item("minecraft:apple")); // the later entry wins
    assert_eq!(slots[1].0, 26);
    assert_eq!(report.skipped_stacks, 6);
}

#[test]
fn huge_lists_are_bounded() {
    let big = Tag::List(
        (0..200_000)
            .map(|i| {
                Tag::Compound(
                    Compound::new()
                        .with("Slot", (i % 27) as i8)
                        .with("id", "minecraft:stick")
                        .with("count", 1i32),
                )
            })
            .collect(),
    );
    let mut report = LoadReport::default();
    let slots = decode_slot_list(Some(&big), 27, &mut report);
    assert!(slots.len() <= 27);
    let wrong_type = Tag::Int(5);
    assert!(decode_slot_list(Some(&wrong_type), 27, &mut report).is_empty());
}

#[test]
fn enchantments_with_unknown_names_or_levels_remain_on_disk_after_wear() {
    let c = Compound::new()
        .with("id", "minecraft:diamond_sword")
        .with("count", 1i32)
        .with(
            "components",
            Compound::new().with(
                "minecraft:enchantments",
                Compound::new()
                    .with("minecraft:sharpness", 3i32)
                    .with("minecraft:made_up", 1i32)
                    .with("minecraft:unbreaking", 0i32)
                    .with("minecraft:mending", 1000i32),
            ),
        );
    let Ok(Decoded::Stack(mut s)) = decode(&c) else {
        panic!()
    };
    assert_eq!(s.meta.as_ref().unwrap().enchantments.len(), 1);
    s.damage = 6;
    let saved = encode_stack(&s, None).unwrap();
    let saved = saved.get("components").and_then(Tag::as_compound).unwrap();
    assert_eq!(saved.get_i32("minecraft:damage"), Some(6));
    assert_eq!(
        saved.get("minecraft:enchantments"),
        c.get("components")
            .and_then(Tag::as_compound)
            .unwrap()
            .get("minecraft:enchantments")
    );
}

// ---- files written by vanilla's own codecs (`cargo xtask check-anvil write`) ----------------

fn vanilla_fixture(name: &str) -> Compound {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/vanilla")
        .join(name);
    crate::state::read_nbt_file(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .unwrap_or_else(|| panic!("missing fixture {}", path.display()))
}

#[test]
#[ignore = "requires a separately supplied local reference fixture"]
fn stacks_written_by_vanilla_read_correctly() {
    let root = vanilla_fixture("vanilla_items.dat");
    let Some(Tag::List(list)) = root.get("items") else {
        panic!("no items");
    };
    let stacks: Vec<ItemStack> = list
        .iter()
        .map(|t| match decode_stack(t) {
            Ok(Decoded::Stack(s)) => s,
            other => panic!("{t:?}: {other:?}"),
        })
        .collect();
    assert_eq!(stacks.len(), 9);
    assert_eq!(stacks[0], ItemStack::new(item("minecraft:cobblestone"), 64));
    assert_eq!(stacks[1].damage, 123);
    let meta = |i: usize| stacks[i].meta.as_ref().unwrap().clone();
    assert_eq!(meta(2).custom_name.as_deref(), Some("Plain Name"));
    // A styled component is flattened to its plain text.
    assert_eq!(meta(3).custom_name.as_deref(), Some("Red and bold"));
    assert_eq!(meta(4).lore, ["first line", "second part"]);
    let ench: Vec<(&str, u8)> = meta(5)
        .enchantments
        .iter()
        .map(|e| {
            (
                composter_data::enchantments::name(u32::from(e.id)).unwrap(),
                e.level,
            )
        })
        .collect();
    assert_eq!(
        ench,
        [("minecraft:sharpness", 5), ("minecraft:unbreaking", 3)]
    );
    assert!(meta(6).unbreakable);
    assert_eq!(stacks[7].damage, 7);
    let all = meta(7);
    assert_eq!(all.custom_name.as_deref(), Some("Everything"));
    assert_eq!(all.lore, ["lore"]);
    assert!(all.unbreakable);
    assert_eq!(all.enchantments.len(), 1);
    assert_eq!(stacks[8].item, item("minecraft:stick"));
    assert!(!stacks[8].stacks_with(&ItemStack::new(stacks[8].item, 1)));
    for (i, tag) in list.iter().enumerate() {
        assert_eq!(
            encode_stack(&stacks[i], None).map(Tag::Compound).as_ref(),
            Some(tag),
            "stack {i}"
        );
        let mut changed = stacks[i].clone();
        changed.count = 2;
        let saved = encode_stack(&changed, None).unwrap();
        assert_eq!(
            saved.get("components"),
            tag.as_compound().unwrap().get("components"),
            "stack {i}"
        );
    }
}

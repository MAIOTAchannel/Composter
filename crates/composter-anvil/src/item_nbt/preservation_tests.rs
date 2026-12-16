//! Data-loss regressions: vanilla-format stacks and slot lists must survive a load, an in-game
//! edit and a save with every component (modelled or not) still on disk.

use composter_nbt::{Compound, Tag};
use composter_world::ItemStack;

use super::*;

fn item(name: &str) -> u32 {
    composter_data::items::id(name).unwrap_or_else(|| panic!("no item {name}"))
}

fn styled(s: &str) -> Tag {
    Tag::Compound(
        Compound::new()
            .with("text", s)
            .with("color", "gold")
            .with("italic", Tag::Byte(0))
            .with("bold", Tag::Byte(1)),
    )
}

fn stack_nbt(id: &str, count: i32, components: Compound) -> Compound {
    let c = Compound::new().with("id", id).with("count", count);
    if components.is_empty() {
        c
    } else {
        c.with("components", components)
    }
}

fn load(c: &Compound) -> ItemStack {
    match decode_compound(c).unwrap() {
        Decoded::Stack(s) => s,
        Decoded::Empty => panic!("empty stack"),
    }
}

fn components_of(c: &Compound) -> Compound {
    c.get("components")
        .and_then(Tag::as_compound)
        .cloned()
        .unwrap_or_default()
}

fn inner_item() -> Compound {
    stack_nbt(
        "minecraft:diamond_sword",
        1,
        Compound::new()
            .with("minecraft:damage", 7)
            .with("minecraft:custom_name", styled("Inner"))
            .with(
                "minecraft:attribute_modifiers",
                Tag::List(vec![Tag::Compound(
                    Compound::new()
                        .with("type", "minecraft:attack_damage")
                        .with("id", "mod:bonus")
                        .with("amount", 4.5f64)
                        .with("operation", "add_value")
                        .with("slot", "mainhand"),
                )]),
            )
            .with("mod:secret", Compound::new().with("n", 5i64)),
    )
}

fn page(s: &str) -> Tag {
    Tag::Compound(Compound::new().with("raw", s).with("filtered", s))
}

/// `(item id, components)` for every kind of data the task names.
fn samples() -> Vec<(&'static str, Compound)> {
    vec![
        (
            "minecraft:written_book",
            Compound::new().with(
                "minecraft:written_book_content",
                Compound::new()
                    .with("title", Compound::new().with("raw", "T"))
                    .with("author", "Steve")
                    .with("generation", 1)
                    .with("pages", Tag::List(vec![page("p1")])),
            ),
        ),
        (
            "minecraft:writable_book",
            Compound::new().with(
                "minecraft:writable_book_content",
                Compound::new().with("pages", Tag::List(vec![page("x")])),
            ),
        ),
        (
            "minecraft:filled_map",
            Compound::new()
                .with("minecraft:map_id", 12)
                .with("minecraft:map_color", 0x12_34_56)
                .with(
                    "minecraft:map_decorations",
                    Compound::new().with(
                        "m",
                        Compound::new()
                            .with("type", "minecraft:target_x")
                            .with("x", 1.0f64)
                            .with("z", 2.0f64)
                            .with("rotation", 0.0f32),
                    ),
                ),
        ),
        (
            "minecraft:white_banner",
            Compound::new()
                .with(
                    "minecraft:banner_patterns",
                    Tag::List(vec![Tag::Compound(
                        Compound::new()
                            .with("pattern", "minecraft:creeper")
                            .with("color", "red"),
                    )]),
                )
                .with("minecraft:custom_name", styled("Flag")),
        ),
        (
            "minecraft:enchanted_book",
            Compound::new().with(
                "minecraft:stored_enchantments",
                Compound::new()
                    .with("minecraft:sharpness", 5)
                    .with("mod:ghost", 2),
            ),
        ),
        (
            "minecraft:potion",
            Compound::new().with(
                "minecraft:potion_contents",
                Compound::new()
                    .with("potion", "minecraft:strong_healing")
                    .with("custom_color", 255)
                    .with(
                        "custom_effects",
                        Tag::List(vec![Tag::Compound(
                            Compound::new()
                                .with("id", "minecraft:speed")
                                .with("amplifier", Tag::Byte(1))
                                .with("duration", 200),
                        )]),
                    ),
            ),
        ),
        (
            "minecraft:diamond_chestplate",
            Compound::new()
                .with("minecraft:custom_name", styled("Plate"))
                .with(
                    "minecraft:lore",
                    Tag::List(vec![
                        styled("l1"),
                        Tag::Compound(Compound::new().with("text", "l2")),
                    ]),
                )
                .with(
                    "minecraft:enchantments",
                    Compound::new()
                        .with("minecraft:protection", 4)
                        .with("mod:unknown_ench", 1),
                )
                .with(
                    "minecraft:attribute_modifiers",
                    Tag::List(vec![Tag::Compound(
                        Compound::new()
                            .with("type", "minecraft:armor")
                            .with("id", "minecraft:x")
                            .with("amount", 2.0f64)
                            .with("operation", "add_value")
                            .with("slot", "chest"),
                    )]),
                )
                .with(
                    "minecraft:trim",
                    Compound::new().with("material", "minecraft:gold"),
                )
                .with("minecraft:repair_cost", 3)
                .with("minecraft:custom_data", Compound::new().with("k", "v"))
                .with(
                    "mod:thing",
                    Compound::new().with("nested", Tag::List(vec![Tag::Int(1)])),
                )
                .with("othermod:flag", Tag::Byte(1))
                .with("!minecraft:food", Compound::new()),
        ),
        (
            "minecraft:bundle",
            Compound::new().with(
                "minecraft:bundle_contents",
                Tag::List(vec![
                    Tag::Compound(inner_item()),
                    Tag::Compound(stack_nbt("minecraft:apple", 3, Compound::new())),
                    Tag::Compound(stack_nbt("mod:alien_item", 2, Compound::new())),
                ]),
            ),
        ),
        (
            "minecraft:chest",
            Compound::new().with(
                "minecraft:container",
                Tag::List(vec![Tag::Compound(
                    Compound::new()
                        .with("slot", 0)
                        .with("item", Tag::Compound(inner_item())),
                )]),
            ),
        ),
        (
            "minecraft:red_shulker_box",
            Compound::new()
                .with(
                    "minecraft:container",
                    Tag::List(vec![
                        Tag::Compound(
                            Compound::new()
                                .with("slot", 3)
                                .with("item", Tag::Compound(inner_item())),
                        ),
                        Tag::Compound(Compound::new().with("slot", 4).with(
                            "item",
                            Tag::Compound(stack_nbt(
                                "minecraft:bundle",
                                1,
                                Compound::new().with(
                                    "minecraft:bundle_contents",
                                    Tag::List(vec![Tag::Compound(stack_nbt(
                                        "minecraft:apple",
                                        2,
                                        Compound::new(),
                                    ))]),
                                ),
                            )),
                        )),
                    ]),
                )
                .with("minecraft:custom_name", styled("Box")),
        ),
        (
            "minecraft:red_shulker_box",
            // Contents that cannot be modelled (nested shulker box, unknown item).
            Compound::new().with(
                "minecraft:container",
                Tag::List(vec![
                    Tag::Compound(Compound::new().with("slot", 0).with(
                        "item",
                        Tag::Compound(stack_nbt("minecraft:blue_shulker_box", 1, Compound::new())),
                    )),
                    Tag::Compound(Compound::new().with("slot", 1).with(
                        "item",
                        Tag::Compound(stack_nbt("mod:alien_item", 1, Compound::new())),
                    )),
                ]),
            ),
        ),
        (
            "minecraft:player_head",
            Compound::new().with(
                "minecraft:profile",
                Compound::new().with("name", "Notch").with(
                    "properties",
                    Tag::List(vec![Tag::Compound(
                        Compound::new()
                            .with("name", "textures")
                            .with("value", "abc"),
                    )]),
                ),
            ),
        ),
    ]
}

#[test]
fn every_sample_survives_load_and_save_unchanged() {
    for (id, components) in samples() {
        let original = stack_nbt(id, 1, components);
        let stack = load(&original);
        let saved = encode_stack(&stack, None).unwrap();
        assert_eq!(saved, original, "{id} changed on a plain round trip");
    }
}

#[test]
fn every_sample_survives_moving_splitting_and_damage() {
    for (id, components) in samples() {
        let original = stack_nbt(id, 5, components.clone());
        // Split: the half that stays and the half that moves.
        let mut half = load(&original);
        half.count = 2;
        let saved = encode_stack(&half, None).unwrap();
        assert_eq!(saved.get("count"), Some(&Tag::Int(2)));
        assert_eq!(
            components_of(&saved),
            components,
            "{id} lost data when split"
        );
        // Moved to another slot of a list that had a different stack there before.
        let other = Compound::new()
            .with("Slot", 1i8)
            .with("id", "minecraft:stick")
            .with("count", 1);
        let prev = [(9usize, &other)].into_iter().collect();
        let list = encode_slot_list(&[(9, &half)], &prev);
        let Tag::List(entries) = list else { panic!() };
        assert_eq!(
            components_of(entries[0].as_compound().unwrap()),
            components,
            "{id} lost data when moved"
        );
    }
    // Damage change on a damageable item with unknown components.
    let components = Compound::new()
        .with("minecraft:damage", 3)
        .with("mod:thing", Compound::new().with("a", 1))
        .with("minecraft:custom_name", styled("Hurt"));
    let mut stack = load(&stack_nbt(
        "minecraft:diamond_pickaxe",
        1,
        components.clone(),
    ));
    assert_eq!(stack.damage, 3);
    stack.damage = 4;
    let saved = components_of(&encode_stack(&stack, None).unwrap());
    let mut expected = components;
    expected.insert("minecraft:damage", 4);
    assert_eq!(saved, expected);
}

fn slot_entry(slot: i8, id: &str, count: i32) -> Tag {
    let mut c = stack_nbt(id, count, Compound::new());
    c.insert("Slot", slot);
    Tag::Compound(c)
}

#[test]
fn unreadable_slot_entries_are_kept_when_the_list_is_rewritten() {
    let alien = slot_entry(2, "mod:alien_item", 1);
    let too_many = slot_entry(3, "minecraft:stick", 120);
    let out_of_range = slot_entry(100, "minecraft:apple", 1);
    let not_a_compound = Tag::Int(7);
    let list = Tag::List(vec![
        slot_entry(0, "minecraft:apple", 1),
        alien.clone(),
        too_many.clone(),
        out_of_range.clone(),
        not_a_compound.clone(),
    ]);
    let mut report = LoadReport::default();
    let loaded = decode_slot_list(Some(&list), 27, &mut report);
    assert_eq!(loaded.len(), 1);
    let mut changed = loaded[0].1.clone();
    changed.count = 9;
    let previous = previous_by_slot(Some(&list));
    let saved = encode_slot_list_keeping(Some(&list), 27, &[(0, &changed)], &previous);
    let Tag::List(entries) = saved else { panic!() };
    for kept in [&alien, &too_many, &out_of_range, &not_a_compound] {
        assert!(entries.contains(kept), "dropped unreadable entry {kept:?}");
    }
    assert!(entries.iter().any(|e| {
        e.as_compound().is_some_and(|c| {
            c.get_str("id") == Some("minecraft:apple") && c.get("count") == Some(&Tag::Int(9))
        })
    }));
}

#[test]
fn a_new_stack_in_the_slot_of_an_unreadable_entry_wins_on_reload() {
    let alien = slot_entry(2, "mod:alien_item", 1);
    let list = Tag::List(vec![alien.clone()]);
    let new = ItemStack::new(item("minecraft:stick"), 4);
    let previous = previous_by_slot(Some(&list));
    let saved = encode_slot_list_keeping(Some(&list), 27, &[(2, &new)], &previous);
    let mut report = LoadReport::default();
    let reloaded = decode_slot_list(Some(&saved), 27, &mut report);
    assert_eq!(reloaded, vec![(2, new)]);
    let Tag::List(entries) = saved else { panic!() };
    assert!(entries.contains(&alien));
}

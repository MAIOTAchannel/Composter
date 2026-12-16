use super::*;

fn raw_stack(slot: Option<i8>, id: &str, count: i32, components: Compound) -> Compound {
    let mut c = Compound::new().with("id", id).with("count", count);
    if let Some(slot) = slot {
        c.insert("Slot", slot);
    }
    if !components.is_empty() {
        c.insert("components", components);
    }
    c
}

#[test]
fn saving_a_player_keeps_unreadable_items_and_all_components() {
    let d = Dirs::new("player-keeps-items");
    let mut s = d.storage();
    s.save_player(uuid(), &sample_player()).unwrap();
    let path = s.player_file(uuid());
    let mut root = read_root(&path);
    let rich = Compound::new()
        .with(
            "minecraft:custom_name",
            Compound::new().with("text", "N").with("bold", Tag::Byte(1)),
        )
        .with("minecraft:bundle_contents", Tag::List(Vec::new()))
        .with("mod:thing", Compound::new().with("a", 1));
    let alien = raw_stack(Some(5), "mod:alien_item", 1, Compound::new());
    let huge = raw_stack(Some(6), "minecraft:stick", 120, Compound::new());
    let ender_alien = raw_stack(Some(4), "mod:alien_item", 1, Compound::new());
    let head = raw_stack(None, "mod:alien_helmet", 1, Compound::new());
    root.insert(
        "Inventory",
        Tag::List(vec![
            Tag::Compound(raw_stack(Some(1), "minecraft:bundle", 2, rich.clone())),
            Tag::Compound(alien.clone()),
            Tag::Compound(huge.clone()),
        ]),
    );
    root.insert(
        "EnderItems",
        Tag::List(vec![
            Tag::Compound(raw_stack(Some(0), "minecraft:bundle", 1, rich.clone())),
            Tag::Compound(ender_alien.clone()),
        ]),
    );
    root.insert(
        "equipment",
        Compound::new()
            .with("head", head.clone())
            .with("mod:slot", Compound::new().with("k", 1)),
    );
    fs::write(&path, encode_gz(&root).unwrap()).unwrap();
    let mut data = s.load_player(uuid()).unwrap().unwrap();
    // In-game edits: split the bundle stack and move it to another slot.
    data.inventory[0].1.count = 1;
    data.inventory[0].0 = 7;
    data.ender_items[0].1.count = 1;
    s.save_player(uuid(), &data).unwrap();
    let saved = read_root(&path);
    let Some(Tag::List(inventory)) = saved.get("Inventory") else {
        panic!("no Inventory");
    };
    assert!(inventory.contains(&Tag::Compound(alien)), "{inventory:?}");
    assert!(inventory.contains(&Tag::Compound(huge)), "{inventory:?}");
    let moved = inventory
        .iter()
        .filter_map(Tag::as_compound)
        .find(|c| c.get("Slot") == Some(&Tag::Byte(7)))
        .expect("moved stack");
    assert_eq!(moved.get("count"), Some(&Tag::Int(1)));
    assert_eq!(moved.get("components"), Some(&Tag::Compound(rich.clone())));
    let Some(Tag::List(ender)) = saved.get("EnderItems") else {
        panic!("no EnderItems");
    };
    assert!(ender.contains(&Tag::Compound(ender_alien)), "{ender:?}");
    assert!(
        ender
            .iter()
            .filter_map(Tag::as_compound)
            .any(|c| c.get("components") == Some(&Tag::Compound(rich.clone())))
    );
    let equipment = saved.get("equipment").and_then(Tag::as_compound).unwrap();
    assert_eq!(equipment.get("head"), Some(&Tag::Compound(head)));
    assert!(equipment.get("mod:slot").is_some());
}

//! Block entities must survive load and save: unknown payloads, unknown fields and item
//! stacks the model cannot represent.

use super::*;

const POS: BlockPos = BlockPos::new(1, 70, 2);

fn chunk_with(block: &str, at: BlockPos) -> Chunk {
    let mut chunk = Chunk::new(at.chunk(), "minecraft:plains");
    chunk.set_block(
        (at.x & 15) as usize,
        at.y,
        (at.z & 15) as usize,
        composter_data::blocks::default_state(block).unwrap(),
    );
    chunk
}

fn slot(slot: i8, id: &str, count: i32) -> Tag {
    Tag::Compound(
        Compound::new()
            .with("Slot", slot)
            .with("id", id)
            .with("count", count),
    )
}

fn base_entry(id: &str, at: BlockPos) -> Compound {
    Compound::new()
        .with("id", id)
        .with("x", at.x)
        .with("y", at.y)
        .with("z", at.z)
        .with("keepPacked", false)
}

fn load(chunk: &mut Chunk, entries: &[Compound]) -> Tag {
    let list = Tag::List(entries.iter().cloned().map(Tag::Compound).collect());
    let root = Compound::new().with("block_entities", list.clone());
    load_into(chunk, &root, &mut LoadReport::default());
    list
}

fn find<'a>(out: &'a [Tag], id: &str) -> &'a Compound {
    out.iter()
        .filter_map(Tag::as_compound)
        .find(|c| c.get_str("id") == Some(id))
        .unwrap_or_else(|| panic!("no `{id}` entry in {out:?}"))
}

fn items_of(entry: &Compound) -> &Vec<Tag> {
    let Some(Tag::List(items)) = entry.get("Items") else {
        panic!("no Items in {entry:?}");
    };
    items
}

#[test]
fn an_edited_chest_keeps_unmodelled_items_and_fields() {
    let alien = slot(1, "mod:alien_item", 2);
    let huge = slot(2, "minecraft:stick", 120);
    let mut entry = base_entry("minecraft:chest", POS)
        .with(
            "Items",
            Tag::List(vec![
                slot(0, "minecraft:apple", 4),
                alien.clone(),
                huge.clone(),
            ]),
        )
        .with("lock", "key")
        .with("components", Compound::new().with("mod:data", 1))
        .with("mod:field", Tag::Byte(1));
    let mut chunk = chunk_with("minecraft:chest", POS);
    let previous = load(&mut chunk, std::slice::from_ref(&entry));
    let Some(BlockEntity::Container { items, .. }) = chunk.block_entity_mut(POS) else {
        panic!("chest did not load");
    };
    items[0].as_mut().unwrap().count = 1;
    let out = merge_for_save(&chunk, Some(&previous));
    let saved = find(&out, "minecraft:chest");
    let items = items_of(saved);
    assert!(items.contains(&alien), "alien item dropped: {items:?}");
    assert!(items.contains(&huge), "oversized stack dropped: {items:?}");
    for key in ["lock", "components", "mod:field"] {
        assert_eq!(saved.get(key), entry.get(key), "{key} lost");
    }
    entry.insert("keepPacked", false);
}

#[test]
fn edited_hoppers_and_furnaces_keep_unmodelled_items() {
    for (block, id, size) in [
        ("minecraft:hopper", "minecraft:hopper", 5usize),
        ("minecraft:furnace", "minecraft:furnace", 3),
        ("minecraft:dispenser", "minecraft:dispenser", 9),
        ("minecraft:barrel", "minecraft:barrel", 27),
    ] {
        let alien = slot((size - 1) as i8, "mod:alien_item", 1);
        let entry = base_entry(id, POS).with(
            "Items",
            Tag::List(vec![slot(0, "minecraft:apple", 4), alien.clone()]),
        );
        let mut chunk = chunk_with(block, POS);
        let previous = load(&mut chunk, &[entry]);
        match chunk.block_entity_mut(POS) {
            Some(BlockEntity::Container { items, .. }) => items[0].as_mut().unwrap().count = 2,
            Some(BlockEntity::Hopper { items, .. }) => items[0].as_mut().unwrap().count = 2,
            Some(BlockEntity::Furnace(f)) => f.items[0].as_mut().unwrap().count = 2,
            other => panic!("{id}: unexpected {other:?}"),
        }
        let out = merge_for_save(&chunk, Some(&previous));
        assert!(
            items_of(find(&out, id)).contains(&alien),
            "{id} dropped its alien item"
        );
    }
}

#[test]
fn unknown_block_entity_types_survive_even_without_a_known_block() {
    let widget = base_entry("mod:widget", POS)
        .with("payload", Compound::new().with("n", 3i64))
        .with("Items", Tag::List(vec![slot(0, "mod:alien_item", 1)]));
    // Namespaced ids of other mods, and a minecraft id this server has never heard of.
    let future = base_entry("minecraft:future_thing", BlockPos::new(3, 70, 4)).with("x2", 1);
    let mut chunk = Chunk::new(POS.chunk(), "minecraft:plains");
    let previous = load(&mut chunk, &[widget.clone(), future.clone()]);
    let out = merge_for_save(&chunk, Some(&previous));
    assert!(out.contains(&Tag::Compound(widget)), "{out:?}");
    assert!(out.contains(&Tag::Compound(future)), "{out:?}");
}

#[test]
fn known_types_without_their_block_are_still_cleaned_up_like_vanilla() {
    let stale = base_entry("minecraft:chest", POS).with("Items", Tag::List(Vec::new()));
    let mut chunk = Chunk::new(POS.chunk(), "minecraft:plains");
    let previous = load(&mut chunk, &[stale]);
    assert!(merge_for_save(&chunk, Some(&previous)).is_empty());
}

#[test]
fn an_unmodified_chunk_keeps_every_block_entity_byte_for_byte() {
    let sign = base_entry("minecraft:sign", POS)
        .with("is_waxed", Tag::Byte(1))
        .with(
            "front_text",
            Compound::new().with("has_glowing_text", Tag::Byte(0)),
        );
    let mut chunk = chunk_with("minecraft:oak_sign", POS);
    let shulker_pos = BlockPos::new(4, 70, 4);
    chunk.set_block(
        4,
        70,
        4,
        composter_data::blocks::default_state("minecraft:shulker_box").unwrap(),
    );
    let shulker = base_entry("minecraft:shulker_box", shulker_pos)
        .with("Items", Tag::List(vec![slot(0, "mod:alien_item", 1)]));
    let chest_pos = BlockPos::new(5, 70, 5);
    chunk.set_block(
        5,
        70,
        5,
        composter_data::blocks::default_state("minecraft:chest").unwrap(),
    );
    let chest = base_entry("minecraft:chest", chest_pos)
        .with(
            "Items",
            Tag::List(vec![slot(3, "minecraft:apple", 1), slot(4, "mod:alien", 1)]),
        )
        .with(
            "CustomName",
            Compound::new()
                .with("text", "Styled")
                .with("bold", Tag::Byte(1)),
        );
    let previous = load(&mut chunk, &[sign.clone(), shulker.clone(), chest.clone()]);
    let out = merge_for_save(&chunk, Some(&previous));
    for entry in [sign, shulker, chest] {
        assert!(
            out.contains(&Tag::Compound(entry.clone())),
            "{entry:?} changed: {out:?}"
        );
    }
}

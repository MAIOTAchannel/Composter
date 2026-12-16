mod common;

use common::*;
use composter_anvil::AnvilStorage;
use composter_nbt::{Compound, Tag};
use composter_world::{
    Chunk, ChunkStorage, Enchantment, EntityCommon, EntityData, EntityRecord, ItemMeta, ItemStack,
};
use uuid::Uuid;

fn base(id: &str, uuid: u128, data: EntityData) -> EntityRecord {
    EntityRecord {
        id: id.to_string(),
        uuid: Uuid::from_u128(uuid),
        position: [3.5, -60.0, 4.25],
        motion: [0.0, -0.0784, 0.0],
        rotation: [45.0, -10.0],
        on_ground: true,
        common: EntityCommon::default(),
        data,
    }
}

fn unknown(uuid: u128) -> EntityRecord {
    let raw = Compound::new()
        .with("id", "mcs:modded_thing")
        .with("Pos", Tag::List(vec![Tag::Double(1.0); 3]))
        .with("UUID", Tag::IntArray(vec![0, 0, 0, uuid as i32]))
        .with("Secret", Compound::new().with("level", 9i32));
    let mut record = base("mcs:modded_thing", uuid, EntityData::Unknown);
    record.position = [1.0; 3];
    record.motion = [0.0; 3];
    record.rotation = [0.0; 2];
    record.on_ground = false;
    record.uuid = Uuid::from_u128(uuid);
    record.common.extra = raw;
    record
}

fn sword() -> ItemStack {
    let mut stack = ItemStack::new(composter_data::items::id("minecraft:diamond_sword").unwrap(), 1);
    stack.damage = 7;
    stack.meta = Some(
        ItemMeta {
            custom_name: Some("Excalibur".to_string()),
            enchantments: vec![Enchantment { id: 3, level: 2 }],
            ..ItemMeta::default()
        }
        .into(),
    );
    stack
}

#[test]
fn entities_round_trip_in_the_separate_entity_region() {
    let world = TempWorld::new("entities");
    let pos = at(33, -2);
    let mut cow_common = EntityCommon::default();
    cow_common.extra.insert("CustomName", "\"Bessie\"");
    cow_common
        .extra
        .insert("Tags", Tag::List(vec![Tag::string("pet")]));
    cow_common.extra.insert("ForcedAge", 0i32);
    cow_common.extra.insert("AgeLocked", false);
    let mut cow = base(
        "minecraft:cow",
        1,
        EntityData::Mob {
            health: 7.5,
            hurt_time: 3,
            death_time: 0,
            persistence_required: true,
            can_pick_up_loot: false,
            age: Some(-1200),
            in_love: Some(0),
            variant: None,
            size: None,
        },
    );
    cow.common = cow_common;
    cow.common.fire = 20;
    cow.common.fall_distance = 1.5;
    let mut item = base(
        "minecraft:item",
        2,
        EntityData::Item {
            stack: sword(),
            age: 120,
            pickup_delay: 10,
        },
    );
    item.common
        .extra
        .insert("Thrower", Tag::IntArray(vec![1, 2, 3, 4]));
    item.common.extra.insert("Health", 5i16);
    let pearl = base(
        "minecraft:ender_pearl",
        3,
        EntityData::Projectile {
            stack: ItemStack::new(composter_data::items::id("minecraft:ender_pearl").unwrap(), 1),
            owner: Some(Uuid::from_u128(77)),
            left_owner: true,
            has_been_shot: true,
        },
    );
    let orb = base(
        "minecraft:experience_orb",
        4,
        EntityData::Orb {
            value: 37,
            count: 4,
            age: 250,
            health: 5,
        },
    );
    let stored = vec![cow, item, pearl, orb, unknown(9)];
    {
        let mut s = AnvilStorage::open(&world.0).unwrap();
        let mut chunk = Chunk::new(pos, "minecraft:plains");
        chunk.entities = stored.clone();
        s.save(&chunk).unwrap();
        s.flush().unwrap();
        // Java's layout: a sibling `entities` folder next to `region`.
        assert!(
            world
                .0
                .join("dimensions/minecraft/overworld/entities/r.1.-1.mca")
                .is_file()
        );
    }
    let mut s = AnvilStorage::open(&world.0).unwrap();
    let loaded = s.load(pos).unwrap().unwrap();
    assert_eq!(loaded.entities, stored);
    assert!(!loaded.entities_unreadable);

    // Emptying the list empties the file entry; an untouched neighbour stays empty.
    let mut chunk = loaded;
    chunk.entities.clear();
    s.save(&chunk).unwrap();
    s.flush().unwrap();
    assert!(s.load(pos).unwrap().unwrap().entities.is_empty());
}

#[test]
fn an_unreadable_entity_file_is_left_untouched() {
    let world = TempWorld::new("entities-bad");
    let pos = at(0, 0);
    let mut s = AnvilStorage::open(&world.0).unwrap();
    let mut chunk = Chunk::new(pos, "minecraft:plains");
    chunk.entities = vec![unknown(5)];
    s.save(&chunk).unwrap();
    s.flush().unwrap();
    drop(s);
    let file = world
        .0
        .join("dimensions/minecraft/overworld/entities/r.0.0.mca");
    let before = std::fs::read(&file).unwrap();
    // Damage the location entry of the chunk (slot 0): it now points outside the file.
    let mut damaged = before.clone();
    damaged[0..4].copy_from_slice(&[0x00, 0xFF, 0xFF, 0x01]);
    std::fs::write(&file, &damaged).unwrap();
    let mut s = AnvilStorage::open(&world.0).unwrap();
    let mut loaded = s.load(pos).unwrap().unwrap();
    assert!(loaded.entities_unreadable);
    loaded.entities = vec![unknown(6)];
    s.save(&loaded).unwrap();
    s.flush().unwrap();
    drop(s);
    assert_eq!(std::fs::read(&file).unwrap(), damaged);
}

#[test]
fn a_container_entitys_items_round_trip_and_keep_unreadable_entries() {
    let mut slots: Vec<Option<ItemStack>> = vec![None; 27];
    slots[0] = Some(sword());
    slots[26] = Some(ItemStack::new(composter_data::items::id("minecraft:stone").unwrap(), 17));
    let tag = composter_anvil::slot_list_to_nbt(&slots, None);
    let back = composter_anvil::slot_list_from_nbt(Some(&tag), 27);
    assert_eq!(back, slots);
    // The chest boat's 27 slots: the Slot byte is the index.
    let Tag::List(entries) = &tag else { panic!("a list") };
    assert_eq!(entries.len(), 2);
    // A hopper minecart has five; an entry past them is not read.
    let five = composter_anvil::slot_list_from_nbt(Some(&tag), 5);
    assert_eq!(five.len(), 5);
    assert!(five[0].is_some() && five[1..].iter().all(Option::is_none));
    // An entry of an item this build does not know survives the next save.
    let mut with_unknown = entries.clone();
    with_unknown.push(Tag::Compound(
        Compound::new()
            .with("Slot", Tag::Byte(9))
            .with("id", "mcs:modded_thing")
            .with("count", 1i32),
    ));
    let previous = Tag::List(with_unknown);
    let kept = composter_anvil::slot_list_to_nbt(&slots, Some(&previous));
    let Tag::List(kept) = kept else { panic!("a list") };
    assert!(kept.iter().any(|e| matches!(e, Tag::Compound(c) if c.get("id") == Some(&Tag::String("mcs:modded_thing".into())))));
}

#[test]
fn arrows_keep_their_stack_in_the_lower_case_item_field_and_falling_blocks_write_cancel_drop() {
    use composter_anvil::{entity_from_nbt, entity_to_nbt};
    let arrow = Compound::new()
        .with("id", "minecraft:trident")
        .with("Pos", Tag::List(vec![Tag::Double(1.0); 3]))
        .with("UUID", Tag::IntArray(vec![0, 0, 0, 5]))
        .with(
            "item",
            Compound::new()
                .with("id", "minecraft:trident")
                .with("count", 1i32)
                .with(
                    "components",
                    Compound::new().with(
                        "minecraft:enchantments",
                        Compound::new().with("minecraft:loyalty", 3i32),
                    ),
                ),
        );
    let written = entity_to_nbt(&entity_from_nbt(&arrow));
    assert_eq!(written.get("item"), arrow.get("item"));
    assert!(written.get("Item").is_none(), "a field vanilla does not write");

    let sand = base(
        "minecraft:falling_block",
        6,
        EntityData::FallingBlock {
            state: composter_data::blocks::default_state("minecraft:sand").unwrap(),
            time: 1,
            drop_item: true,
            hurt_entities: false,
            fall_hurt_amount: 0.0,
            fall_hurt_max: 40,
            cancel_drop: false,
        },
    );
    assert_eq!(entity_to_nbt(&sand).get("CancelDrop"), Some(&Tag::Byte(0)));
}

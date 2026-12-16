//! Loot functions through the game: `/item modify`, `/loot` stacks with components, and the
//! unpacking of `LootTable` containers.

use composter_data::blocks;
use composter_world::BlockEntity;

use super::*;
use crate::game::loot_items::{from_loot, to_loot};
use crate::session::ItemMeta;

fn op_client(g: &mut Game, name: &str) -> Client {
    let mut c = loaded(g, name, 2);
    CoreApi::set_op(g, c.uuid, name, true);
    c.drain();
    c
}

fn said(g: &mut Game, c: &mut Client, line: &str) -> Vec<String> {
    c.drain();
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
    messages(&c.drain())
}

fn held(g: &mut Game, c: &Client, slot: u8) -> Option<ItemStack> {
    player_mut(g, c).inventory[usize::from(slot)].clone()
}

fn name_of(stack: &ItemStack) -> &'static str {
    composter_data::items::name(stack.item).unwrap()
}

fn enchantment(stack: &ItemStack, name: &str) -> u8 {
    let id = composter_data::enchantments::id(name).unwrap() as u16;
    stack
        .meta
        .as_ref()
        .and_then(|m| m.enchantments.iter().find(|e| e.id == id).map(|e| e.level))
        .unwrap_or(0)
}

#[test]
fn item_modify_applies_inline_modifiers() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "item replace entity @s hotbar.0 with minecraft:iron_sword");
    let text = said(
        &mut g,
        &mut a,
        "item modify entity @s hotbar.0 {type:\"minecraft:set_enchantments\",enchantments:{\"minecraft:sharpness\":3}}",
    );
    assert_eq!(text, ["Modified 1 slot(s) on admin"]);
    let sword = held(&mut g, &a, 0).unwrap();
    assert_eq!(enchantment(&sword, "minecraft:sharpness"), 3);
    // A list runs its functions in order; `add` and names work on top of what is there.
    let text = said(
        &mut g,
        &mut a,
        "item modify entity @s hotbar.0 [{type:\"minecraft:set_enchantments\",enchantments:{\"minecraft:sharpness\":2},add:true},{type:\"minecraft:set_name\",name:\"Edge\"},{type:\"minecraft:set_lore\",lore:[\"one\",\"two\"]},{type:\"minecraft:set_damage\",damage:0.5}]",
    );
    assert_eq!(text.len(), 1, "{text:?}");
    let sword = held(&mut g, &a, 0).unwrap();
    assert_eq!(enchantment(&sword, "minecraft:sharpness"), 5);
    let meta = sword.meta.as_ref().unwrap();
    assert_eq!(meta.custom_name.as_deref(), Some("Edge"));
    assert_eq!(meta.lore, ["one", "two"]);
    let max = composter_data::items::max_damage(sword.item);
    assert_eq!(sword.damage, max / 2);
    // Stack counts.
    said(&mut g, &mut a, "item replace entity @s hotbar.1 with minecraft:arrow 5");
    said(
        &mut g,
        &mut a,
        "item modify entity @s hotbar.1 {type:\"minecraft:set_count\",count:7,add:true}",
    );
    assert_eq!(held(&mut g, &a, 1).unwrap().count, 12);
    // `discard` empties the slot.
    said(&mut g, &mut a, "item modify entity @s hotbar.1 {type:\"minecraft:discard\"}");
    assert!(held(&mut g, &a, 1).is_none());
    // Nothing to modify.
    assert_eq!(
        said(
            &mut g,
            &mut a,
            "item modify entity @s hotbar.1 {type:\"minecraft:set_count\",count:1}"
        ),
        ["The target does not have slot hotbar.1"]
    );
    assert_eq!(
        said(&mut g, &mut a, "item modify entity @s hotbar.0 nothing"),
        ["Can't find element 'minecraft:nothing' in registry 'minecraft:item_modifier'", "....0 nothing<--[HERE]"]
    );
}

#[test]
fn item_modify_reads_from_another_slot_and_works_on_containers() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    let pos = BlockPos::new(0, 10, 0);
    g.api_set_block(pos, blocks::default_state("minecraft:chest").unwrap());
    g.chunks.ensure_container(pos);
    said(&mut g, &mut a, "item replace entity @s hotbar.0 with minecraft:book");
    let text = said(
        &mut g,
        &mut a,
        "item replace block 0 10 0 container.4 from entity @s hotbar.0 {type:\"minecraft:set_enchantments\",enchantments:{\"minecraft:mending\":1}}",
    );
    assert_eq!(text.len(), 1, "{text:?}");
    let stored = g.chunks.container(pos).unwrap().0[4].clone().unwrap();
    // A book with `set_enchantments` becomes an enchanted book.
    assert_eq!(name_of(&stored), "minecraft:enchanted_book");
    assert_eq!(
        stored.meta.as_ref().unwrap().stored_enchantments.len(),
        1
    );
    let text = said(
        &mut g,
        &mut a,
        "item modify block 0 10 0 container.4 {type:\"minecraft:set_name\",name:\"Tome\"}",
    );
    assert_eq!(text, ["Modified 1 slot(s) at 0, 10, 0"]);
    assert_eq!(
        g.chunks.container(pos).unwrap().0[4].as_ref().unwrap().meta.as_ref().unwrap().custom_name.as_deref(),
        Some("Tome")
    );
}

#[test]
fn loot_gives_stacks_with_components() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    // A dungeon chest holds enchanted books and golden apples; many rolls find an enchanted book
    // whose enchantment is stored, never plain `enchantments`.
    let mut found = false;
    for _ in 0..80 {
        said(&mut g, &mut a, "loot give admin loot minecraft:chests/simple_dungeon");
    }
    for slot in 0..36u8 {
        if let Some(s) = held(&mut g, &a, slot)
            && name_of(&s) == "minecraft:enchanted_book"
        {
            let meta = s.meta.as_ref().unwrap();
            assert_eq!(meta.stored_enchantments.len(), 1);
            assert!(meta.enchantments.is_empty());
            found = true;
        }
    }
    assert!(found, "no enchanted book in 80 dungeon chests");
}

#[test]
fn loot_kill_uses_the_weapon_for_looting() {
    let mut g = game(4, 4);
    let mut a = op_client(&mut g, "admin");
    said(&mut g, &mut a, "summon minecraft:zombie ~ ~ ~");
    said(&mut g, &mut a, "item replace entity @s weapon.mainhand with minecraft:iron_sword");
    said(
        &mut g,
        &mut a,
        "item modify entity @s weapon.mainhand {type:\"minecraft:set_enchantments\",enchantments:{\"minecraft:looting\":3}}",
    );
    let mut most = 0;
    for _ in 0..60 {
        let text = said(&mut g, &mut a, "loot spawn ~ ~ ~ kill @e[type=minecraft:zombie,limit=1]");
        if let Some(line) = text.first()
            && let Some(rest) = line.strip_prefix("Dropped ")
            && let Some((n, item)) = rest.split_once(' ')
            && item.starts_with("[Rotten Flesh]")
            && let Ok(n) = n.parse::<i32>()
        {
            most = most.max(n);
        }
    }
    // 0..=2 plus up to 3 per looting level (uniform 0..=1 times 3 rounds to 0..=3).
    assert!(most > 2, "looting never raised the count: {most}");
}

#[test]
fn stacks_round_trip_through_the_evaluator() {
    let mut stack = ItemStack::new(composter_data::items::id("minecraft:diamond_sword").unwrap(), 1);
    let mut meta = ItemMeta {
        custom_name: Some("Blade".into()),
        lore: vec!["x".into()],
        ..Default::default()
    };
    meta.enchantments.push(crate::session::Enchantment {
        id: composter_data::enchantments::id("minecraft:sharpness").unwrap() as u16,
        level: 4,
    });
    meta.repair_cost = 3;
    stack.meta = Some(meta.into());
    stack.damage = 10;
    let loot = to_loot(&stack);
    assert_eq!(loot.components["minecraft:damage"], 10);
    assert_eq!(loot.components["minecraft:enchantments"]["minecraft:sharpness"], 4);
    // Unchanged components keep the stack exactly.
    assert_eq!(from_loot(&stack, &loot).unwrap(), stack);
    // Components the evaluator adds land in the stack, in the disk form.
    let mut changed = loot.clone();
    changed.components.insert("minecraft:ominous_bottle_amplifier".into(), 2.into());
    changed.components.insert("minecraft:custom_name".into(), "New".into());
    changed.components.remove("minecraft:lore");
    let back = from_loot(&stack, &changed).unwrap();
    let meta = back.meta.as_ref().unwrap();
    assert_eq!(meta.custom_name.as_deref(), Some("New"));
    assert!(meta.lore.is_empty());
    assert_eq!(
        crate::components::get(&back, "minecraft:ominous_bottle_amplifier"),
        Some(composter_nbt::Tag::Int(2))
    );
}

pub(super) fn loot_chest(g: &mut Game, pos: BlockPos, table: &str, seed: i64) {
    g.api_set_block(pos, blocks::default_state("minecraft:chest").unwrap());
    assert!(g.chunks.ensure_container(pos));
    let Some(BlockEntity::Container { loot_table, .. }) = g.chunks.entity_mut(pos) else {
        panic!("no container");
    };
    *loot_table = Some((table.to_owned(), seed));
}

pub(super) fn contents(g: &Game, pos: BlockPos) -> Vec<Option<ItemStack>> {
    g.chunks.container(pos).unwrap().0.to_vec()
}

#[test]
fn a_loot_chest_is_rolled_once_with_its_seed() {
    let mut g = game(4, 4);
    let a = loaded(&mut g, "alice", 2);
    let _ = a;
    let (p1, p2, p3) = (BlockPos::new(0, 10, 0), BlockPos::new(2, 10, 0), BlockPos::new(4, 10, 0));
    loot_chest(&mut g, p1, "minecraft:chests/simple_dungeon", 123_456_789);
    loot_chest(&mut g, p2, "minecraft:chests/simple_dungeon", 123_456_789);
    loot_chest(&mut g, p3, "minecraft:chests/simple_dungeon", 42);
    assert!(contents(&g, p1).iter().all(Option::is_none), "nothing is rolled before the first read");
    g.unpack_loot_chest(p1, Some(0));
    g.unpack_loot_chest(p2, Some(0));
    g.unpack_loot_chest(p3, Some(0));
    let first = contents(&g, p1);
    assert!(first.iter().any(Option::is_some));
    assert_eq!(first, contents(&g, p2), "the same seed rolls the same chest");
    assert_ne!(first, contents(&g, p3));
    let Some(BlockEntity::Container { loot_table, .. }) = g.chunks.entity(p1) else {
        panic!()
    };
    assert!(loot_table.is_none(), "the table is cleared");
    // A second read does not roll again, even after a slot was emptied.
    let mut slot = contents(&g, p1).iter().position(Option::is_some).unwrap();
    g.chunks.container_mut(p1).unwrap().0[slot] = None;
    g.unpack_loot_chest(p1, None);
    slot = contents(&g, p1).iter().filter(|s| s.is_some()).count();
    assert_eq!(slot, first.iter().filter(|s| s.is_some()).count() - 1);
}

#[test]
fn opening_a_loot_chest_fills_the_window() {
    let (mut g, mut c) = (game(4, 4), None);
    let client = loaded(&mut g, "alice", 2);
    c.replace(client);
    let c = c.unwrap();
    let pos = BlockPos::new(1, -60, 0);
    loot_chest(&mut g, pos, "minecraft:chests/simple_dungeon", 7);
    let i = index_of(&g, &c);
    g.use_container_block(i, pos);
    let id = g.block_container_id(pos).unwrap();
    assert!(g.players[i].open_container_id() == Some(id));
    assert!(contents(&g, pos).iter().any(Option::is_some));
}

#[test]
fn breaking_a_loot_chest_drops_its_loot() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    let pos = BlockPos::new(1, -60, 0);
    loot_chest(&mut g, pos, "minecraft:chests/simple_dungeon", 99);
    let before = g.items.len();
    g.apply_block_changes(&[(pos, BlockState::AIR)], crate::game::blocks::ContainerFate::Drop);
    assert!(g.items.len() > before, "the rolled items were dropped");
}

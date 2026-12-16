//! The crafter: redstone crafting, ejection, remainders, disabled slots, the window, the
//! comparator signal, hoppers and storage.
//!
//! Flat world: the grass layer is y = -61, players stand at (0.5, -60, 0.5). Everything is
//! built around z = 5, away from the player.

use composter_data::blocks;

use super::*;
use crate::game::blocks::ContainerFate;
use crate::session::ContainerKind;

type Stack = Option<ItemStack>;

fn at(x: i32, y: i32) -> BlockPos {
    BlockPos::new(x, y, 5)
}

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    (g, c)
}

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn put(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    assert!(g.set_block(pos, state(name, props)), "{pos:?} changes");
}

fn place(g: &mut Game, pos: BlockPos, name: &str, props: &[(&str, &str)]) {
    g.apply_block_changes(&[(pos, state(name, props))], ContainerFate::Drop);
}

fn crafter(g: &mut Game, pos: BlockPos, orientation: &str) {
    put(g, pos, "minecraft:crafter", &[("orientation", orientation)]);
    assert!(g.chunks.ensure_container(pos));
}

fn fill(g: &mut Game, pos: BlockPos, slot: u8, item: Stack) {
    assert!(g.chunks.ensure_container(pos));
    assert!(g.set_block_slot(pos, slot, item), "slot {slot}");
}

fn items_of(g: &Game, pos: BlockPos) -> Vec<Stack> {
    g.chunks.container(pos).expect("a container").0.to_vec()
}

fn count_of(g: &Game, pos: BlockPos, item: &str) -> u32 {
    items_of(g, pos)
        .into_iter()
        .flatten()
        .filter(|s| s.item == item_id(item))
        .map(|s| u32::from(s.count))
        .sum()
}

fn prop_of(g: &Game, pos: BlockPos, key: &str) -> String {
    blocks::properties(g.block_at(pos).unwrap())
        .find(|p| p.0 == key)
        .map(|p| p.1.to_string())
        .unwrap_or_default()
}

fn steps(g: &mut Game, n: usize) {
    for _ in 0..n {
        step(g);
    }
}

fn sounds(updates: &[ViewUpdate]) -> Vec<String> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Sound { sound, .. } => Some(sound.clone()),
            _ => None,
        })
        .collect()
}

/// Four planks in the top left 2 x 2: the crafting table recipe.
fn planks(g: &mut Game, pos: BlockPos, count: u8) {
    for slot in [0, 1, 3, 4] {
        fill(g, pos, slot, some_stack("minecraft:oak_planks", count));
    }
}

fn power(g: &mut Game, pos: BlockPos) {
    // Beside the crafter (not above it): the crafter has no quasi-connectivity.
    place(
        g,
        BlockPos::new(pos.x, pos.y, pos.z + 1),
        "minecraft:redstone_block",
        &[],
    );
}

fn open_window(g: &mut Game, c: &mut Client, pos: BlockPos) {
    set_mode(g, c, GameMode::Survival);
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face: Face::Up,
        cursor: [0.5, 0.5, 0.5],
    });
    step(g);
}

#[test]
fn a_powered_crafter_crafts_after_four_ticks_and_throws_the_result_out_of_its_front() {
    let (mut g, mut c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    planks(&mut g, pos, 2);
    c.drain();
    power(&mut g, pos);
    assert_eq!(prop_of(&g, pos, "triggered"), "true");
    assert!(g.crafter_at(pos).unwrap().triggered);
    assert_eq!(prop_of(&g, pos, "crafting"), "false");
    steps(&mut g, 3);
    assert!(g.items.is_empty(), "nothing before the 4 tick delay");
    step(&mut g);
    assert_eq!(g.items.len(), 1);
    let thrown = g.items.values().next().unwrap();
    assert_eq!(thrown.stack, ItemStack::new(item_id("minecraft:crafting_table"), 1));
    assert!(thrown.position.x > 3.9, "ejected through the east face");
    assert_eq!(prop_of(&g, pos, "crafting"), "true");
    assert!(sounds(&c.drain()).contains(&"minecraft:block.crafter.craft".to_string()));
    // One of every item went into the craft.
    assert_eq!(count_of(&g, pos, "minecraft:oak_planks"), 4);
    // The block tick that crafted is followed by the block entity tick of the same game
    // tick, so `crafting` shows for 6 ticks counting the crafting one.
    steps(&mut g, 4);
    assert_eq!(prop_of(&g, pos, "crafting"), "true");
    step(&mut g);
    assert_eq!(prop_of(&g, pos, "crafting"), "false");
    assert_eq!(g.crafter_at(pos).unwrap().crafting_ticks, 0);
    // One pulse crafts once.
    steps(&mut g, 10);
    assert_eq!(g.items.len(), 1);
}

#[test]
fn a_crafter_without_a_recipe_plays_the_fail_sound_and_keeps_its_items() {
    let (mut g, mut c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    fill(&mut g, pos, 0, some_stack("minecraft:dirt", 3));
    c.drain();
    power(&mut g, pos);
    steps(&mut g, 4);
    assert!(sounds(&c.drain()).contains(&"minecraft:block.crafter.fail".to_string()));
    assert_eq!(count_of(&g, pos, "minecraft:dirt"), 3);
    assert!(g.items.is_empty());
    assert_eq!(prop_of(&g, pos, "crafting"), "false");
}

#[test]
fn the_result_goes_into_the_container_in_front_and_remainders_follow() {
    let (mut g, _c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    put(&mut g, at(4, -60), "minecraft:chest", &[]);
    // Cake: 3 milk buckets, 2 sugar, 1 egg, 3 wheat.
    for (slot, item) in [
        (0, "minecraft:milk_bucket"),
        (1, "minecraft:milk_bucket"),
        (2, "minecraft:milk_bucket"),
        (3, "minecraft:sugar"),
        (4, "minecraft:egg"),
        (5, "minecraft:sugar"),
        (6, "minecraft:wheat"),
        (7, "minecraft:wheat"),
        (8, "minecraft:wheat"),
    ] {
        fill(&mut g, pos, slot, some_stack(item, 1));
    }
    power(&mut g, pos);
    steps(&mut g, 4);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:cake"), 1);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:bucket"), 3);
    assert!(g.items.is_empty());
    assert!(items_of(&g, pos).iter().all(Option::is_none));
}

#[test]
fn a_crafter_only_crafts_on_a_rising_edge() {
    let (mut g, _c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    put(&mut g, at(4, -60), "minecraft:chest", &[]);
    planks(&mut g, pos, 8);
    power(&mut g, pos);
    steps(&mut g, 4);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:crafting_table"), 1);
    steps(&mut g, 10);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:crafting_table"), 1);
    // Unpowered: `triggered` clears, and the next pulse crafts again.
    place(&mut g, BlockPos::new(3, -60, 6), "minecraft:air", &[]);
    assert_eq!(prop_of(&g, pos, "triggered"), "false");
    assert!(!g.crafter_at(pos).unwrap().triggered);
    power(&mut g, pos);
    steps(&mut g, 4);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:crafting_table"), 2);
}

#[test]
fn a_crafter_hands_its_result_to_a_crafter_in_front_one_item_at_a_time() {
    let (mut g, _c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    crafter(&mut g, at(4, -60), "east_up");
    // A slab recipe gives several items: 3 stone make 6 slabs (one row).
    for slot in 0..3 {
        fill(&mut g, pos, slot, some_stack("minecraft:stone", 1));
    }
    power(&mut g, pos);
    steps(&mut g, 4);
    assert_eq!(count_of(&g, at(4, -60), "minecraft:stone_slab"), 6);
    // Spread over the slots rather than stacked in the first.
    let slots = items_of(&g, at(4, -60));
    assert!(slots.iter().flatten().count() > 1);
    assert!(g.items.is_empty());
}

#[test]
fn the_comparator_counts_filled_and_disabled_slots() {
    let (mut g, _c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    assert_eq!(super::super::crafter::comparator_signal(g.crafter_at(pos).unwrap()), 0);
    fill(&mut g, pos, 0, some_stack("minecraft:stone", 1));
    g.crafter_mut(pos).unwrap().disabled = 0b110;
    assert_eq!(super::super::crafter::comparator_signal(g.crafter_at(pos).unwrap()), 3);
}

#[test]
fn right_click_opens_the_window_with_the_slot_states_and_the_result() {
    let (mut g, mut c) = world();
    let pos = BlockPos::new(3, -60, 0);
    crafter(&mut g, pos, "east_up");
    planks(&mut g, pos, 1);
    g.crafter_mut(pos).unwrap().disabled = 1 << 8;
    c.drain();
    open_window(&mut g, &mut c, pos);
    let updates = c.drain();
    let opened: Vec<_> = updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::OpenContainer { kind, items, .. } => Some((*kind, items.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].0, ContainerKind::Crafter);
    // Nine slots and the result display.
    assert_eq!(opened[0].1.len(), 10);
    assert_eq!(opened[0].1[9], some_stack("minecraft:crafting_table", 1));
    let data: Vec<(u8, i32)> = updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::MenuData { index, value } => Some((*index, *value)),
            _ => None,
        })
        .collect();
    assert_eq!(data.len(), 10);
    assert_eq!(data[8], (8, 1));
    assert_eq!(data[0], (0, 0));
    assert_eq!(data[9], (9, 0));
}

#[test]
fn a_slot_is_disabled_from_the_window_and_takes_no_items_until_enabled_again() {
    let (mut g, mut c) = world();
    let pos = BlockPos::new(3, -60, 0);
    crafter(&mut g, pos, "east_up");
    open_window(&mut g, &mut c, pos);
    c.drain();
    c.send(ClientAction::CrafterSlotState {
        slot: 4,
        enabled: false,
    });
    step(&mut g);
    assert!(g.crafter_at(pos).unwrap().is_disabled(4));
    assert!(c
        .drain()
        .iter()
        .any(|u| matches!(u, ViewUpdate::MenuData { index: 4, value: 1 })));
    // A disabled slot counts for the comparator and refuses items.
    assert_eq!(super::super::crafter::comparator_signal(g.crafter_at(pos).unwrap()), 1);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:stone", 4));
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Container(4),
        count: 4,
    });
    step(&mut g);
    assert_eq!(count_of(&g, pos, "minecraft:stone"), 0);
    // Out of range and the result slot are never accepted either.
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Container(9),
        count: 4,
    });
    step(&mut g);
    assert_eq!(count_of(&g, pos, "minecraft:stone"), 0);
    // Enabling it again lets items in.
    c.send(ClientAction::CrafterSlotState {
        slot: 4,
        enabled: true,
    });
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Container(4),
        count: 4,
    });
    step(&mut g);
    assert!(!g.crafter_at(pos).unwrap().is_disabled(4));
    assert_eq!(count_of(&g, pos, "minecraft:stone"), 4);
    // A filled slot cannot be disabled.
    c.send(ClientAction::CrafterSlotState {
        slot: 4,
        enabled: false,
    });
    step(&mut g);
    assert!(!g.crafter_at(pos).unwrap().is_disabled(4));
}

#[test]
fn the_window_shows_the_result_as_the_grid_changes() {
    let (mut g, mut c) = world();
    let pos = BlockPos::new(3, -60, 0);
    crafter(&mut g, pos, "east_up");
    open_window(&mut g, &mut c, pos);
    c.drain();
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:oak_planks", 4));
    for slot in [0u8, 1, 3, 4] {
        c.send(ClientAction::MoveItems {
            from: Slot::Inventory(0),
            to: Slot::Container(slot),
            count: 1,
        });
    }
    step(&mut g);
    let last = c
        .drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::SetSlot {
                slot: Slot::Container(9),
                item,
            } => Some(item),
            _ => None,
        })
        .next_back();
    assert_eq!(last, Some(some_stack("minecraft:crafting_table", 1)));
}

#[test]
fn hoppers_fill_the_emptier_enabled_slots_and_skip_disabled_ones() {
    let (mut g, _c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    put(&mut g, at(3, -59), "minecraft:hopper", &[("facing", "down")]);
    fill(&mut g, at(3, -59), 0, some_stack("minecraft:stone", 3));
    g.crafter_mut(pos).unwrap().disabled = 0b0111_1111;
    steps(&mut g, 40);
    let slots = items_of(&g, pos);
    // Only slots 7 and 8 are enabled: the three items spread over them, the first slot first
    // (`smallerStackExist` lets a slot take another item only while the later ones are not
    // emptier).
    assert_eq!(count_of(&g, pos, "minecraft:stone"), 3);
    assert!(slots[..7].iter().all(Option::is_none));
    let (a, b) = (
        slots[7].as_ref().map_or(0, |s| s.count),
        slots[8].as_ref().map_or(0, |s| s.count),
    );
    assert_eq!(a + b, 3);
    assert!(a.abs_diff(b) <= 1, "{a} {b}");
}

#[test]
fn breaking_a_crafter_drops_its_contents() {
    let (mut g, _c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    fill(&mut g, pos, 2, some_stack("minecraft:stone", 5));
    g.apply_block_changes(
        &[(pos, state("minecraft:air", &[]))],
        ContainerFate::Drop,
    );
    let dropped: u32 = g
        .items
        .values()
        .filter(|i| i.stack.item == item_id("minecraft:stone"))
        .map(|i| u32::from(i.stack.count))
        .sum();
    assert_eq!(dropped, 5);
}

#[test]
fn a_crafter_keeps_its_slots_disabled_state_and_power_over_a_restart() {
    use composter_anvil::{AnvilStateStorage, AnvilStorage};

    let dir = std::env::temp_dir().join(format!(
        "composter-crafter-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let open = || {
        game_with(
            config(2, 4),
            Arc::new(FlatGenerator),
            Box::new(AnvilStorage::open(&dir).unwrap()),
            Box::new(AnvilStateStorage::open(&dir, &dir).unwrap()),
        )
    };
    let pos = at(3, -60);
    {
        let mut g = open();
        let _c = loaded(&mut g, "alice", 2);
        crafter(&mut g, pos, "south_up");
        fill(&mut g, pos, 0, some_stack("minecraft:stone", 7));
        {
            let crafter = g.crafter_mut(pos).unwrap();
            crafter.disabled = 0b1_0010_0000;
            crafter.triggered = true;
            crafter.crafting_ticks = 3;
        }
        g.shutdown("restart");
    }
    {
        let mut g = open();
        g.chunks.acquire(pos.chunk());
        assert!(g.chunks.ensure(pos.chunk()));
        let crafter = g.crafter_at(pos).expect("a crafter").clone();
        assert_eq!(crafter.items.len(), 9);
        assert_eq!(crafter.items[0], some_stack("minecraft:stone", 7));
        assert_eq!(crafter.disabled, 0b1_0010_0000);
        assert!(crafter.triggered);
        assert_eq!(crafter.crafting_ticks, 3);
        assert_eq!(prop_of(&g, pos, "orientation"), "south_up");
        g.shutdown("done");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_crafting_crafter_fires_crafter_recipe_crafted_for_players_nearby() {
    let (mut g, _c) = world();
    let pos = at(3, -60);
    crafter(&mut g, pos, "east_up");
    planks(&mut g, pos, 2);
    g.fired_triggers.clear();
    power(&mut g, pos);
    steps(&mut g, 4);
    assert!(g.fired_triggers.iter().any(|t| t == "crafter_recipe_crafted"));
}

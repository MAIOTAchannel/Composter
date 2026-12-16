//! Chiseled bookshelves, lecterns, decorated pots, cauldrons, beacons, conduits and books.

use composter_data::blocks;
use composter_nbt::Tag;
use composter_world::{BlockEntity, Position};

use super::*;
use crate::components;
use crate::game::blocks::ContainerFate;
use crate::session::{ContainerKind, GameMode, ItemStack};

const SPOT: BlockPos = BlockPos::new(3, -60, 0);

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("state {name}"))
}

fn world(mode: GameMode) -> (Game, Client) {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    player_mut(&mut g, &c).position = Position {
        x: 3.5,
        y: -60.0,
        z: 3.5,
    };
    c.drain();
    (g, c)
}

fn click(g: &mut Game, c: &Client, pos: BlockPos, face: Face, cursor: [f32; 3]) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face,
        cursor,
    });
    step(g);
}

// ---- chiseled bookshelf ----

fn shelf_state() -> BlockState {
    state(
        "minecraft:chiseled_bookshelf",
        &[
            ("facing", "north"),
            ("slot_0_occupied", "false"),
            ("slot_1_occupied", "false"),
            ("slot_2_occupied", "false"),
            ("slot_3_occupied", "false"),
            ("slot_4_occupied", "false"),
            ("slot_5_occupied", "false"),
        ],
    )
}

#[test]
fn the_click_position_picks_the_bookshelf_slot() {
    use crate::game::bookshelf::hit_slot;
    let s = shelf_state();
    // Seen from the north the left column is at the larger x.
    assert_eq!(hit_slot(s, Face::North, [0.9, 0.9, 0.0]), Some(0));
    assert_eq!(hit_slot(s, Face::North, [0.5, 0.9, 0.0]), Some(1));
    assert_eq!(hit_slot(s, Face::North, [0.1, 0.9, 0.0]), Some(2));
    assert_eq!(hit_slot(s, Face::North, [0.9, 0.1, 0.0]), Some(3));
    assert_eq!(hit_slot(s, Face::North, [0.1, 0.1, 0.0]), Some(5));
    assert_eq!(hit_slot(s, Face::South, [0.5, 0.5, 1.0]), None, "the back");
}

#[test]
fn books_go_into_and_out_of_the_clicked_slot_and_drive_the_comparator() {
    let (mut g, mut c) = world(GameMode::Survival);
    g.set_block(SPOT, shelf_state());
    assert!(g.chunks.ensure_data_entity(SPOT));
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:book", 2),
    );
    c.drain();
    click(&mut g, &c, SPOT, Face::North, [0.5, 0.9, 1.0]);
    let Some(BlockEntity::ChiseledBookshelf(shelf)) = g.chunks.entity(SPOT) else {
        panic!("no bookshelf");
    };
    assert!(shelf.items[1].is_some());
    assert_eq!(shelf.last_interacted_slot, 1);
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 1);
    assert_eq!(
        blocks::properties(g.block_at(SPOT).unwrap())
            .find(|(k, _)| *k == "slot_1_occupied")
            .map(|(_, v)| v),
        Some("true")
    );
    assert_eq!(
        crate::game::bookshelf::comparator_signal(match g.chunks.entity(SPOT) {
            Some(BlockEntity::ChiseledBookshelf(s)) => s,
            _ => panic!(),
        }),
        2
    );
    // A click on the occupied slot takes the book back.
    give(&mut g, &c, Slot::Inventory(0), None);
    click(&mut g, &c, SPOT, Face::North, [0.5, 0.9, 1.0]);
    let Some(BlockEntity::ChiseledBookshelf(shelf)) = g.chunks.entity(SPOT) else {
        panic!("no bookshelf");
    };
    assert!(shelf.items[1].is_none());
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_some());
}

// ---- decorated pot ----

#[test]
fn a_pot_takes_one_item_at_a_time_of_the_same_kind() {
    let (mut g, mut c) = world(GameMode::Survival);
    g.set_block(
        SPOT,
        state(
            "minecraft:decorated_pot",
            &[
                ("cracked", "false"),
                ("facing", "north"),
                ("waterlogged", "false"),
            ],
        ),
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:stick", 5),
    );
    c.drain();
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    let pot = g.pot_state(SPOT).expect("pot");
    assert_eq!(pot.item.as_ref().map(|i| i.count), Some(2));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)).unwrap().count, 3);
    // Another item does not fit: the pot wobbles negatively and keeps its content.
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:apple", 1),
    );
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    assert_eq!(g.pot_state(SPOT).unwrap().item.map(|i| i.count), Some(2));
}

#[test]
fn a_broken_pot_drops_its_sherds_in_the_item() {
    let (mut g, _c) = world(GameMode::Survival);
    let pot = state(
        "minecraft:decorated_pot",
        &[
            ("cracked", "false"),
            ("facing", "north"),
            ("waterlogged", "false"),
        ],
    );
    g.set_block(SPOT, pot);
    assert!(g.chunks.ensure_data_entity(SPOT));
    let sherds = composter_world::Component(Tag::Compound(composter_nbt::Compound::new().with(
        "back",
        composter_nbt::Compound::new().with("id", "minecraft:archer_pottery_sherd"),
    )));
    if let Some(BlockEntity::DecoratedPot(p)) = g.chunks.entity_mut(SPOT) {
        p.sherds = Some(sherds.clone());
    }
    g.apply_block_changes(&[(SPOT, BlockState::AIR)], ContainerFate::Drop);
    let loot = g.pot_loot(SPOT, pot).expect("the pot has loot of its own");
    assert_eq!(loot.len(), 1);
    assert_eq!(
        crate::components::get(&loot[0], "minecraft:pot_decorations"),
        Some(sherds.0.clone())
    );
    assert_eq!(
        crate::game::pot::sherd_names(&sherds),
        [
            Some("minecraft:archer_pottery_sherd".to_owned()),
            None,
            None,
            None
        ]
    );
}

const POT_TABLE: &str = "minecraft:pots/trial_chambers/corridor";

fn loot_pot(g: &mut Game, sherds: Option<composter_world::Component>, seed: i64) {
    let pot = state(
        "minecraft:decorated_pot",
        &[("cracked", "false"), ("facing", "north"), ("waterlogged", "false")],
    );
    g.set_block(SPOT, pot);
    assert!(g.chunks.ensure_data_entity(SPOT));
    if let Some(BlockEntity::DecoratedPot(p)) = g.chunks.entity_mut(SPOT) {
        p.sherds = sherds;
        p.loot_table = Some((POT_TABLE.to_owned(), seed));
    }
}

#[test]
fn breaking_a_pot_with_a_pending_loot_table_rolls_and_drops_it() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    let sherds = composter_world::Component(Tag::Compound(composter_nbt::Compound::new().with(
        "back",
        composter_nbt::Compound::new().with("id", "minecraft:archer_pottery_sherd"),
    )));
    loot_pot(&mut g, Some(sherds), 1234);
    let before = g.items.len();
    g.apply_block_changes(&[(SPOT, BlockState::AIR)], ContainerFate::Drop);
    // The rolled contents drop (`Containers.dropContents` after `getItem` unpacked the table); the pot
    // item that keeps the sherds comes from the block's own loot table (`drop_loot`).
    assert_eq!(g.items.len(), before + 1, "the rolled contents drop");
    assert!(g.chunks.pot_sherds.contains_key(&SPOT), "the sherds are kept for the pot's loot");
}

#[test]
fn the_pot_loot_roll_follows_its_seed_and_happens_once() {
    let mut g = game(4, 4);
    let _c = loaded(&mut g, "alice", 2);
    loot_pot(&mut g, None, 99);
    g.unpack_loot(SPOT, None);
    let first = g.pot_state(SPOT).expect("pot");
    assert!(first.loot_table.is_none(), "the table is cleared");
    let rolled = first.item.clone().expect("the corridor table gives an item");
    // The same seed gives the same stack; reading again does not roll again.
    g.unpack_loot(SPOT, None);
    assert_eq!(g.pot_state(SPOT).unwrap().item, Some(rolled.clone()));
    loot_pot(&mut g, None, 99);
    g.unpack_loot(SPOT, None);
    assert_eq!(g.pot_state(SPOT).unwrap().item, Some(rolled));
}

// ---- lectern ----

fn lectern_state(has_book: bool) -> BlockState {
    state(
        "minecraft:lectern",
        &[
            ("facing", "north"),
            ("has_book", if has_book { "true" } else { "false" }),
            ("powered", "false"),
        ],
    )
}

fn book(pages: usize) -> ItemStack {
    let mut stack = stack("minecraft:writable_book", 1);
    let list = (0..pages)
        .map(|n| Tag::String(format!("page {n}")))
        .collect();
    components::set(
        &mut stack,
        "minecraft:writable_book_content",
        Some(Tag::Compound(
            composter_nbt::Compound::new().with("pages", Tag::List(list)),
        )),
    );
    stack
}

#[test]
fn a_book_goes_onto_the_lectern_and_the_comparator_follows_the_page() {
    let (mut g, mut c) = world(GameMode::Survival);
    g.set_block(SPOT, lectern_state(false));
    assert!(g.chunks.ensure_data_entity(SPOT));
    give(&mut g, &c, Slot::Inventory(0), Some(book(5)));
    c.drain();
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    let lectern = g.lectern_state(SPOT).expect("lectern");
    assert!(lectern.book.is_some());
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_none());
    assert!(
        blocks::properties(g.block_at(SPOT).unwrap()).any(|(k, v)| k == "has_book" && v == "true")
    );
    g.lectern_set_page(SPOT, 4);
    let lectern = g.lectern_state(SPOT).unwrap();
    assert_eq!(lectern.page, 4);
    assert_eq!(crate::game::lectern::comparator_signal(&lectern), 15);
    // The page is clamped to the book.
    g.lectern_set_page(SPOT, 99);
    assert_eq!(g.lectern_state(SPOT).unwrap().page, 4);
}

#[test]
fn the_book_can_be_clicked_out_of_the_lectern_menu_and_the_menu_stays_open() {
    let (mut g, mut c) = world(GameMode::Survival);
    g.set_block(SPOT, lectern_state(false));
    assert!(g.chunks.ensure_data_entity(SPOT));
    give(&mut g, &c, Slot::Inventory(0), Some(book(5)));
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    // The next use opens the menu (the hand is empty now).
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    c.drain();
    let i = index_of(&g, &c);
    assert!(g.open_container_slot(i, 0).flatten().is_some(), "the menu holds the book");
    // `LecternMenu` has no `mayPickup` rule: a click takes the book like from any other slot.
    c.send(ClientAction::MoveItems {
        from: Slot::Container(0),
        to: Slot::Cursor,
        count: 1,
    });
    step(&mut g);
    assert!(g.lectern_state(SPOT).unwrap().book.is_none());
    assert!(
        blocks::properties(g.block_at(SPOT).unwrap()).any(|(k, v)| k == "has_book" && v == "false")
    );
    // The window is still there, with its empty slot (the client closes its screen itself).
    assert!(g.open_container_slot(i, 0).is_some_and(|slot| slot.is_none()));
}

// ---- beacon ----

#[test]
fn beacon_effect_choices_follow_the_levels() {
    use crate::game::beacon::validate_effects;
    let speed = composter_data::alchemy::effect_by_name("speed").unwrap().id;
    let regen = composter_data::alchemy::effect_by_name("regeneration")
        .unwrap()
        .id;
    assert!(validate_effects(Some(speed), None, 1));
    assert!(
        !validate_effects(Some(regen), None, 4),
        "regeneration is only a secondary"
    );
    assert!(
        !validate_effects(None, Some(regen), 3),
        "secondary needs level 4"
    );
    assert!(validate_effects(Some(speed), Some(regen), 4));
    assert!(
        !validate_effects(Some(speed), Some(regen), 3),
        "secondary needs level 4"
    );
    assert!(validate_effects(Some(speed), Some(speed), 4));
    assert!(validate_effects(None, None, 0));
}

#[test]
fn a_pyramid_gives_the_beacon_its_levels_and_pulses_effects() {
    let (mut g, mut c) = world(GameMode::Survival);
    let iron = state("minecraft:iron_block", &[]);
    let beacon = BlockPos::new(3, -50, 0);
    for step in 1..=2 {
        for x in beacon.x - step..=beacon.x + step {
            for z in beacon.z - step..=beacon.z + step {
                g.set_block(BlockPos::new(x, beacon.y - step, z), iron);
            }
        }
    }
    g.set_block(beacon, state("minecraft:beacon", &[]));
    assert!(g.chunks.ensure_data_entity(beacon));
    if let Some(BlockEntity::Beacon(b)) = g.chunks.entity_mut(beacon) {
        b.primary = Some("minecraft:speed".into());
    }
    player_mut(&mut g, &c).position = Position {
        x: 3.5,
        y: -49.0,
        z: 0.5,
    };
    c.drain();
    for _ in 0..90 {
        step(&mut g);
    }
    let state = g.beacon_state(beacon).expect("beacon");
    assert_eq!(state.levels, 2);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::EffectUpdate(e) if e.effect == composter_data::alchemy::effect_by_name("speed").unwrap().id)),
        "the player in range got speed"
    );
}

#[test]
fn the_beacon_window_stores_the_choice_and_uses_up_the_payment() {
    let (mut g, mut c) = world(GameMode::Survival);
    let beacon = BlockPos::new(3, -50, 0);
    g.set_block(beacon, state("minecraft:beacon", &[]));
    assert!(g.chunks.ensure_data_entity(beacon));
    if let Some(BlockEntity::Beacon(b)) = g.chunks.entity_mut(beacon) {
        b.levels = 1;
    }
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:iron_ingot", 3),
    );
    player_mut(&mut g, &c).position = Position {
        x: 3.5,
        y: -49.0,
        z: 2.5,
    };
    c.drain();
    click(&mut g, &c, beacon, Face::Up, [0.5, 1.0, 0.5]);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::OpenContainer {
            kind: ContainerKind::Beacon,
            ..
        }
    )));
    c.send(ClientAction::MoveItems {
        from: Slot::Inventory(0),
        to: Slot::Container(0),
        count: 1,
    });
    step(&mut g);
    let speed = i32::from(composter_data::alchemy::effect_by_name("speed").unwrap().id);
    c.send(ClientAction::SetBeacon {
        primary: Some(speed),
        secondary: None,
    });
    step(&mut g);
    let state = g.beacon_state(beacon).unwrap();
    assert_eq!(state.primary.as_deref(), Some("minecraft:speed"));
    // A tier-four choice is refused at level one.
    let regen = i32::from(
        composter_data::alchemy::effect_by_name("regeneration")
            .unwrap()
            .id,
    );
    c.send(ClientAction::SetBeacon {
        primary: Some(regen),
        secondary: None,
    });
    step(&mut g);
    assert_eq!(
        g.beacon_state(beacon).unwrap().primary.as_deref(),
        Some("minecraft:speed")
    );
}

// ---- conduit ----

#[test]
fn a_conduit_needs_water_around_it_and_counts_its_frame() {
    let (mut g, _c) = world(GameMode::Survival);
    let centre = BlockPos::new(3, -50, 0);
    let water = state("minecraft:water", &[("level", "0")]);
    for ox in -1..=1 {
        for oy in -1..=1 {
            for oz in -1..=1 {
                g.set_block(
                    BlockPos::new(centre.x + ox, centre.y + oy, centre.z + oz),
                    water,
                );
            }
        }
    }
    let prismarine = state("minecraft:prismarine", &[]);
    // The eight corners of the 5x5x5 ring are not part of the frame; an edge middle is.
    g.set_block(BlockPos::new(centre.x + 2, centre.y, centre.z), prismarine);
    g.set_block(BlockPos::new(centre.x, centre.y + 2, centre.z), prismarine);
    let frame = g.conduit_frame(centre).expect("water core");
    assert_eq!(frame.len(), 2);
    g.set_block(
        centre,
        state("minecraft:conduit", &[("waterlogged", "true")]),
    );
    // With a dry corner the shape is not formed.
    g.set_block(
        BlockPos::new(centre.x + 1, centre.y + 1, centre.z + 1),
        BlockState::AIR,
    );
    assert!(g.conduit_frame(centre).is_none());
}

// ---- cauldron ----

#[test]
fn a_water_bucket_fills_a_cauldron_and_a_bottle_takes_a_third() {
    let (mut g, mut c) = world(GameMode::Survival);
    g.set_block(SPOT, state("minecraft:cauldron", &[]));
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:water_bucket", 1),
    );
    c.drain();
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    assert_eq!(
        blocks::name(g.block_at(SPOT).unwrap()),
        Some("minecraft:water_cauldron")
    );
    assert_eq!(
        slot_of(&g, &c, Slot::Inventory(0)).map(|s| s.item),
        Some(item_id("minecraft:bucket"))
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:glass_bottle", 1),
    );
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    let level = blocks::properties(g.block_at(SPOT).unwrap())
        .find(|(k, _)| *k == "level")
        .map(|(_, v)| v);
    assert_eq!(level, Some("2"), "a bottle takes one level of the three");
    // An empty bucket takes the water only from a full cauldron.
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:bucket", 1),
    );
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    assert_eq!(
        blocks::name(g.block_at(SPOT).unwrap()),
        Some("minecraft:water_cauldron")
    );
}

// ---- books ----

#[test]
fn editing_a_writable_book_stores_pages_and_signing_turns_it_into_a_written_book() {
    let (mut g, mut c) = world(GameMode::Survival);
    give(
        &mut g,
        &c,
        Slot::Inventory(0),
        some_stack("minecraft:writable_book", 1),
    );
    c.drain();
    c.send(ClientAction::EditBook {
        slot: 0,
        pages: vec!["Hello".into(), "World".into()],
        title: None,
    });
    step(&mut g);
    let held = slot_of(&g, &c, Slot::Inventory(0)).unwrap();
    assert_eq!(held.item, item_id("minecraft:writable_book"));
    assert_eq!(crate::game::lectern::page_count(&held), 2);
    c.send(ClientAction::EditBook {
        slot: 0,
        pages: vec!["Hello".into(), "World".into()],
        title: Some("Greetings".into()),
    });
    step(&mut g);
    let signed = slot_of(&g, &c, Slot::Inventory(0)).unwrap();
    assert_eq!(signed.item, item_id("minecraft:written_book"));
    assert!(!components::has(&signed, "minecraft:writable_book_content"));
    let Some(Tag::Compound(content)) = components::get(&signed, "minecraft:written_book_content")
    else {
        panic!("no written book content");
    };
    assert_eq!(content.get_str("title"), Some("Greetings"));
    assert_eq!(content.get_str("author"), Some("alice"));
    // A signed book is not editable, and an over-long page is refused.
    c.send(ClientAction::EditBook {
        slot: 0,
        pages: vec!["changed".into()],
        title: None,
    });
    step(&mut g);
    assert_eq!(
        crate::game::lectern::page_count(&slot_of(&g, &c, Slot::Inventory(0)).unwrap()),
        2
    );
    give(
        &mut g,
        &c,
        Slot::Inventory(1),
        some_stack("minecraft:writable_book", 1),
    );
    c.send(ClientAction::EditBook {
        slot: 1,
        pages: vec!["x".repeat(1025)],
        title: None,
    });
    step(&mut g);
    assert!(!components::has(
        &slot_of(&g, &c, Slot::Inventory(1)).unwrap(),
        "minecraft:writable_book_content"
    ));
}

// ---- events: lectern book taken, book edited ----

fn spy_on(g: &mut Game, kind: &'static str, handler: impl Fn(&mut Vec<f64>, &mut Vec<Option<ItemStack>>) -> bool + Send + 'static) {
    let (script, _) = script(move |_, event| {
        if let Event::Occurrence { kind: k, nums, stacks, cancelled, .. } = event
            && *k == kind
        {
            *cancelled = handler(nums, stacks);
        }
    });
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
}

#[test]
#[allow(clippy::type_complexity)]
fn a_vetoed_take_leaves_the_book_on_the_lectern() {
    let (mut g, c) = world(GameMode::Survival);
    g.set_block(SPOT, lectern_state(false));
    assert!(g.chunks.ensure_data_entity(SPOT));
    give(&mut g, &c, Slot::Inventory(0), Some(book(5)));
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    click(&mut g, &c, SPOT, Face::Up, [0.5, 1.0, 0.5]);
    g.lectern_set_page(SPOT, 2);
    let taken: std::sync::Arc<std::sync::Mutex<Vec<(Vec<f64>, bool)>>> = Default::default();
    let log = taken.clone();
    spy_on(&mut g, "player_take_lectern_book", move |nums, stacks| {
        log.lock().unwrap().push((nums.clone(), stacks[0].is_some()));
        true
    });
    let i = index_of(&g, &c);
    g.lectern_button(i, SPOT, 3);
    assert!(g.lectern_state(SPOT).unwrap().book.is_some(), "the veto keeps the book");
    assert_eq!(*taken.lock().unwrap(), vec![(vec![3.0, -60.0, 0.0, 2.0], true)]);
    spy_on(&mut g, "player_take_lectern_book", |_, _| false);
    g.lectern_button(i, SPOT, 3);
    assert!(g.lectern_state(SPOT).unwrap().book.is_none());
    assert!(slot_of(&g, &c, Slot::Inventory(0)).is_some());
}

#[test]
fn a_listener_can_change_or_veto_a_book_edit() {
    let (mut g, mut c) = world(GameMode::Survival);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:writable_book", 1));
    spy_on(&mut g, "player_edit_book", |nums, stacks| {
        assert_eq!(nums, &vec![0.0, 0.0]);
        assert_eq!(stacks[0].as_ref().map(|s| s.item), stacks[1].as_ref().map(|s| s.item));
        let mut changed = stacks[1].clone().unwrap();
        let content = composter_nbt::Compound::new().with("pages", Tag::List(vec![Tag::String("changed".into())]));
        components::set(&mut changed, "minecraft:writable_book_content", Some(Tag::Compound(content)));
        stacks[1] = Some(changed);
        false
    });
    c.drain();
    c.send(ClientAction::EditBook { slot: 0, pages: vec!["a".into(), "b".into()], title: None });
    step(&mut g);
    let held = slot_of(&g, &c, Slot::Inventory(0)).unwrap();
    assert_eq!(crate::game::lectern::page_count(&held), 1, "the listener's pages win");
    // Signing: the listener sees the written book as the proposal and may veto it.
    spy_on(&mut g, "player_edit_book", |nums, stacks| {
        assert_eq!(nums, &vec![0.0, 1.0]);
        assert_eq!(stacks[1].as_ref().map(|s| s.item), composter_data::items::id("minecraft:written_book"));
        true
    });
    c.drain();
    c.send(ClientAction::EditBook { slot: 0, pages: vec!["a".into()], title: Some("T".into()) });
    step(&mut g);
    let held = slot_of(&g, &c, Slot::Inventory(0)).unwrap();
    assert_eq!(held.item, item_id("minecraft:writable_book"), "a vetoed signing keeps the writable book");
    assert!(set_slots(&c.drain()).iter().any(|(s, _)| *s == Slot::Inventory(0)), "the client gets the true slot");
}

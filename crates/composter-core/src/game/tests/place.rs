//! Placing blocks with the rules of `composter-blocks` (orientation and other properties from the
//! placement context are covered here and in `blocks.rs`): the held block item on the clicked
//! face, replaceable blocks replaced, the body of every player respected with the real
//! collision boxes.
//!
//! Flat world: the grass layer is y = -61, a player stands at (0.5, -60, 0.5) (body
//! 0.6 x 1.8, or 1.5 high sneaking). `GROUND` is the block clicked to build on top of it and
//! `ABOVE` the block that gets placed there.

use composter_data::{blocks, items};

use super::*;
use crate::extension::InteractAction;
use crate::session::{EquipmentSlot, OFFHAND_SLOT};

const GROUND: BlockPos = BlockPos::new(3, -61, 0);
const ABOVE: BlockPos = BlockPos::new(3, -60, 0);

// ---- helpers ----

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn stone() -> BlockState {
    state("minecraft:stone")
}

fn world(mode: GameMode) -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    (g, c)
}

fn put(g: &mut Game, pos: BlockPos, block: BlockState) {
    assert!(g.set_block(pos, block), "{pos:?} changes");
}

fn use_on(c: &Client, hand: Hand, pos: BlockPos, face: Face) {
    c.send(ClientAction::UseItemOn {
        hand,
        pos,
        face,
        cursor: [0.5, 0.5, 0.5],
    });
}

fn stones(g: &mut Game, c: &Client, count: u8) {
    give(
        g,
        c,
        Slot::Inventory(0),
        some_stack("minecraft:stone", count),
    );
}

fn held_stack(g: &Game, c: &Client) -> Option<ItemStack> {
    let p = player(g, c);
    p.inventory[usize::from(p.held)].clone()
}

fn equipment_updates(updates: &[ViewUpdate]) -> Vec<(i32, EquipmentSlot, Option<ItemStack>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::EntityEquipment {
                entity_id,
                slot,
                item,
            } => Some((*entity_id, *slot, item.clone())),
            _ => None,
        })
        .collect()
}

/// A click that must be refused: nothing changes, the client is told the true state of the
/// clicked and the target block (where the world has one) and of its hands, and no `BlockPlace`
/// event is the result.
fn expect_rejected(g: &mut Game, c: &mut Client, hand: Hand, pos: BlockPos, face: Face) {
    let target = face.offset(pos);
    let before = (g.block_at(pos), g.block_at(target));
    let inventory = player(g, c).inventory.clone();
    c.drain();
    use_on(c, hand, pos, face);
    step(g);
    let updates = c.drain();
    let expected: Vec<_> = [(pos, before.0), (target, before.1)]
        .into_iter()
        .filter_map(|(p, s)| s.map(|s| (p, s)))
        .collect();
    assert_eq!(block_changes(&updates), expected, "{pos:?} {face:?}");
    let p = player(g, c);
    let slots = set_slots(&updates);
    for slot in [p.held, OFFHAND_SLOT] {
        assert!(
            slots.contains(&(
                Slot::Inventory(slot),
                p.inventory[usize::from(slot)].clone()
            )),
            "slot {slot} is resent: {slots:?}"
        );
    }
    assert_eq!((g.block_at(pos), g.block_at(target)), before);
    assert_eq!(player(g, c).inventory, inventory, "nothing consumed");
}

/// Records every `BlockPlace` and lets the test change its state or cancel it.
#[derive(Default)]
struct Hooks {
    seen: Vec<(BlockPos, BlockState, BlockState, Hand)>,
    set_state: Option<BlockState>,
    cancel: bool,
}

fn hooked(mode: GameMode) -> (Game, Client, Arc<Mutex<Hooks>>, Log) {
    let hooks = Arc::new(Mutex::new(Hooks::default()));
    let shared = Arc::clone(&hooks);
    let (mut g, log) = scripted(move |_, event| {
        if let Event::BlockPlace {
            pos,
            state,
            replaced,
            hand,
            cancelled,
            ..
        } = event
        {
            let mut h = shared.lock().unwrap();
            h.seen.push((*pos, *state, *replaced, *hand));
            if let Some(s) = h.set_state {
                *state = s;
            }
            *cancelled = h.cancel;
        }
    });
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    (g, c, hooks, log)
}

// ---- the basic rules ----

#[test]
fn placing_uses_the_held_block_and_tells_every_viewer() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let mut far = loaded(&mut g, "far", 2);
    far.walk_to(0.5, 200.5);
    settle(&mut g);
    set_mode(&mut g, &a, GameMode::Creative);
    // The held slot is the selected one, not the first.
    a.send(ClientAction::CreativeSetSlot {
        slot: Slot::Inventory(4),
        item: some_stack("minecraft:stone", 64),
    });
    a.send(ClientAction::SetHeldSlot(4));
    step(&mut g);
    for c in [&mut a, &mut b, &mut far] {
        c.drain();
    }
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
    for c in [&mut a, &mut b] {
        let updates = c.drain();
        assert_eq!(block_changes(&updates), vec![(ABOVE, stone())]);
        assert_eq!(light_updates(&updates), vec![ABOVE.chunk()]);
    }
    let updates = far.drain();
    assert!(
        block_changes(&updates).is_empty(),
        "not a viewer of the chunk"
    );
    assert!(light_updates(&updates).is_empty());
    // Creative does not consume, and the accepted placement needs no slot update.
    assert_eq!(
        player(&g, &a).inventory[4],
        some_stack("minecraft:stone", 64)
    );
}

#[test]
fn the_placed_block_takes_its_state_from_the_placement_context() {
    let (mut g, a) = world(GameMode::Creative);
    let has = |s: BlockState, k: &str, v: &str| blocks::properties(s).any(|p| p == (k, v));
    // On top of the ground, the player looking south (yaw 0).
    for (n, name) in [
        "minecraft:oak_log",
        "minecraft:oak_stairs",
        "minecraft:stone_slab",
        "minecraft:glass",
    ]
    .into_iter()
    .enumerate()
    {
        give(&mut g, &a, Slot::Inventory(0), some_stack(name, 1));
        let target = BlockPos::new(3, -60, n as i32);
        use_on(&a, Hand::Main, BlockPos::new(3, -61, n as i32), Face::Up);
        step(&mut g);
        let placed = g.block_at(target).unwrap();
        assert_eq!(blocks::name(placed), Some(name), "{name}");
        match name {
            "minecraft:oak_log" => assert!(has(placed, "axis", "y")),
            "minecraft:oak_stairs" => {
                assert!(has(placed, "facing", "south") && has(placed, "half", "bottom"));
            }
            "minecraft:stone_slab" => assert!(has(placed, "type", "bottom")),
            _ => assert_eq!(placed, state(name)),
        }
    }
    // A log against the side of a block lies along that axis.
    put(&mut g, BlockPos::new(3, -60, -2), stone());
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:oak_log", 1),
    );
    use_on(&a, Hand::Main, BlockPos::new(3, -60, -2), Face::East);
    step(&mut g);
    let log = g.block_at(BlockPos::new(4, -60, -2)).unwrap();
    assert!(
        has(log, "axis", "x"),
        "{:?}",
        blocks::properties(log).collect::<Vec<_>>()
    );
}

#[test]
fn survival_placing_consumes_one_item_and_the_last_one_empties_the_slot() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, GameMode::Survival);
    stones(&mut g, &a, 2);
    step(&mut g);
    a.drain();
    b.drain();
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    let updates = a.drain();
    assert_eq!(block_changes(&updates), vec![(ABOVE, stone())]);
    assert_eq!(
        set_slots(&updates),
        vec![(Slot::Inventory(0), some_stack("minecraft:stone", 1))]
    );
    let seen = equipment_updates(&b.drain());
    assert_eq!(seen.last().unwrap().2, some_stack("minecraft:stone", 1));
    let entity = player(&g, &a).entity_id;
    use_on(&a, Hand::Main, ABOVE, Face::Up);
    step(&mut g);
    assert_eq!(set_slots(&a.drain()), vec![(Slot::Inventory(0), None)]);
    assert_eq!(player(&g, &a).inventory[0], None);
    assert_eq!(
        equipment_updates(&b.drain()),
        vec![(entity, EquipmentSlot::MainHand, None)]
    );
    assert_eq!(g.block_at(BlockPos::new(3, -59, 0)), Some(stone()));
    // Nothing left to place: rejected.
    expect_rejected(&mut g, &mut a, Hand::Main, ABOVE, Face::Up);
    assert_eq!(g.block_at(BlockPos::new(3, -58, 0)), Some(BlockState::AIR));
}

#[test]
fn the_selected_slot_is_the_one_placed_and_consumed() {
    let (mut g, mut a) = world(GameMode::Survival);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:dirt", 5),
    );
    give(
        &mut g,
        &a,
        Slot::Inventory(3),
        some_stack("minecraft:stone", 5),
    );
    a.send(ClientAction::SetHeldSlot(3));
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
    let inv = &player(&g, &a).inventory;
    assert_eq!(inv[0], some_stack("minecraft:dirt", 5));
    assert_eq!(inv[3], some_stack("minecraft:stone", 4));
    a.drain();
}

#[test]
fn the_off_hand_places_from_slot_40() {
    let (mut g, mut a) = world(GameMode::Survival);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:dirt", 5),
    );
    give(
        &mut g,
        &a,
        Slot::Inventory(OFFHAND_SLOT),
        some_stack("minecraft:stone", 2),
    );
    a.drain();
    use_on(&a, Hand::Off, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
    assert_eq!(
        set_slots(&a.drain()),
        vec![(
            Slot::Inventory(OFFHAND_SLOT),
            some_stack("minecraft:stone", 1)
        )]
    );
    use_on(&a, Hand::Off, ABOVE, Face::Up);
    step(&mut g);
    let inv = &player(&g, &a).inventory;
    assert_eq!(inv[usize::from(OFFHAND_SLOT)], None);
    assert_eq!(
        inv[0],
        some_stack("minecraft:dirt", 5),
        "the main hand is untouched"
    );
    // An empty off hand with items in the main hand places nothing.
    expect_rejected(&mut g, &mut a, Hand::Off, GROUND, Face::Up);
    // Creative does not consume from it either.
    set_mode(&mut g, &a, GameMode::Creative);
    give(
        &mut g,
        &a,
        Slot::Inventory(OFFHAND_SLOT),
        some_stack("minecraft:stone", 1),
    );
    put(&mut g, BlockPos::new(3, -59, 0), BlockState::AIR);
    use_on(&a, Hand::Off, ABOVE, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(3, -59, 0)), Some(stone()));
    assert_eq!(
        player(&g, &a).inventory[usize::from(OFFHAND_SLOT)],
        some_stack("minecraft:stone", 1)
    );
}

#[test]
fn adventure_and_spectator_cannot_place() {
    for mode in [GameMode::Adventure, GameMode::Spectator] {
        let (mut g, mut a) = world(mode);
        stones(&mut g, &a, 3);
        expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Up);
        assert_eq!(g.block_at(ABOVE), Some(BlockState::AIR), "{mode:?}");
        assert_eq!(held_stack(&g, &a), some_stack("minecraft:stone", 3));
    }
}

// ---- rejections ----

#[test]
fn rejected_placements_resync_both_positions_and_the_held_slots() {
    let (mut g, mut a) = world(GameMode::Survival);
    stones(&mut g, &a, 5);
    give(
        &mut g,
        &a,
        Slot::Inventory(1),
        some_stack("minecraft:stick", 5),
    );
    // Occupied target (clicking the side of the ground into the ground).
    expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Down);
    assert_eq!(held_stack(&g, &a), some_stack("minecraft:stone", 5));
    // Clicked block is air.
    expect_rejected(&mut g, &mut a, Hand::Main, BlockPos::new(3, 0, 0), Face::Up);
    // The target is a block that is not replaceable (a torch has no collision but is solid
    // content for this rule).
    put(&mut g, ABOVE, state("minecraft:torch"));
    expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Up);
    put(&mut g, ABOVE, BlockState::AIR);
    // Too far.
    put(&mut g, BlockPos::new(30, -61, 0), stone());
    expect_rejected(
        &mut g,
        &mut a,
        Hand::Main,
        BlockPos::new(30, -61, 0),
        Face::Up,
    );
    // Unloaded chunk: no state to send, nothing happens.
    expect_rejected(
        &mut g,
        &mut a,
        Hand::Main,
        BlockPos::new(100_000, -61, 0),
        Face::Up,
    );
}

#[test]
fn placing_outside_the_world_height_is_rejected() {
    let (mut g, mut a) = world(GameMode::Survival);
    stones(&mut g, &a, 5);
    // Above the build limit (the last block is y = 319).
    put(&mut g, BlockPos::new(1, 319, 1), stone());
    player_mut(&mut g, &a).position.y = 316.0;
    expect_rejected(
        &mut g,
        &mut a,
        Hand::Main,
        BlockPos::new(1, 319, 1),
        Face::Up,
    );
    // Still allowed up to the last block.
    put(&mut g, BlockPos::new(1, 318, 1), stone());
    use_on(&a, Hand::Main, BlockPos::new(1, 318, 1), Face::North);
    a.drain();
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(1, 318, 0)), Some(stone()));
    // Below the bottom: the bedrock layer is y = -64.
    player_mut(&mut g, &a).position.y = -60.0;
    expect_rejected(
        &mut g,
        &mut a,
        Hand::Main,
        BlockPos::new(3, -64, 0),
        Face::Down,
    );
    assert_eq!(
        g.block_at(BlockPos::new(3, -64, 0)),
        Some(BlockState::BEDROCK)
    );
}

#[test]
fn a_block_item_in_the_hand_is_required() {
    let (mut g, mut a) = world(GameMode::Survival);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:stick", 5),
    );
    expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Up);
    assert_eq!(g.block_at(ABOVE), Some(BlockState::AIR));
    give(&mut g, &a, Slot::Inventory(0), None);
    expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Up);
    // A tool is not a block either.
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:diamond_pickaxe", 1),
    );
    expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Up);
}

#[test]
fn an_invalid_cursor_is_rejected() {
    let (mut g, mut a) = world(GameMode::Creative);
    stones(&mut g, &a, 1);
    a.drain();
    let bad = [
        [f32::NAN, 0.5, 0.5],
        [0.5, f32::INFINITY, 0.5],
        [0.5, 0.5, f32::NEG_INFINITY],
        [1.01, 0.5, 0.5],
        [0.5, -0.01, 0.5],
        [0.5, 0.5, 2.0],
        [1e30, 0.0, 0.0],
    ];
    for cursor in bad {
        a.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: GROUND,
            face: Face::Up,
            cursor,
        });
        step(&mut g);
        assert_eq!(g.block_at(ABOVE), Some(BlockState::AIR), "{cursor:?}");
        assert_eq!(
            block_changes(&a.drain()),
            vec![(GROUND, BlockState::GRASS_BLOCK), (ABOVE, BlockState::AIR)],
            "{cursor:?}"
        );
    }
    // The limits themselves are fine.
    for cursor in [[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]] {
        g.set_block(ABOVE, BlockState::AIR);
        a.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: GROUND,
            face: Face::Up,
            cursor,
        });
        step(&mut g);
        assert_eq!(g.block_at(ABOVE), Some(stone()), "{cursor:?}");
    }
}

// ---- replaceable blocks ----

#[test]
fn a_replaceable_clicked_block_is_replaced_instead_of_building_next_to_it() {
    let (mut g, mut a, hooks, _) = hooked(GameMode::Survival);
    stones(&mut g, &a, 4);
    for name in ["minecraft:short_grass", "minecraft:snow", "minecraft:water"] {
        let block = state(name);
        assert!(blocks::is_replaceable(block), "{name}");
        put(&mut g, ABOVE, block);
        a.drain();
        // Clicking the side of the replaceable block: it is the target itself.
        use_on(&a, Hand::Main, ABOVE, Face::East);
        step(&mut g);
        assert_eq!(g.block_at(ABOVE), Some(stone()), "{name}");
        assert_eq!(
            g.block_at(BlockPos::new(4, -60, 0)),
            Some(BlockState::AIR),
            "{name}"
        );
        assert_eq!(
            hooks.lock().unwrap().seen.last().unwrap().0,
            ABOVE,
            "{name}"
        );
        assert_eq!(
            hooks.lock().unwrap().seen.last().unwrap().2,
            block,
            "{name}: replaced"
        );
        assert_eq!(block_changes(&a.drain()), vec![(ABOVE, stone())], "{name}");
        put(&mut g, ABOVE, BlockState::AIR);
    }
}

#[test]
fn a_replaceable_target_is_overwritten_and_the_event_has_the_real_replaced_state() {
    let (mut g, a, hooks, _) = hooked(GameMode::Creative);
    stones(&mut g, &a, 1);
    for name in [
        "minecraft:short_grass",
        "minecraft:tall_grass",
        "minecraft:snow",
        "minecraft:water",
    ] {
        let block = state(name);
        put(&mut g, ABOVE, block);
        use_on(&a, Hand::Main, GROUND, Face::Up);
        step(&mut g);
        assert_eq!(g.block_at(ABOVE), Some(stone()), "{name}");
        let seen = hooks.lock().unwrap().seen.last().cloned().unwrap();
        assert_eq!(seen, (ABOVE, stone(), block, Hand::Main), "{name}");
        put(&mut g, ABOVE, BlockState::AIR);
    }
    // Air as the target: replaced is air.
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(
        hooks.lock().unwrap().seen.last().cloned().unwrap(),
        (ABOVE, stone(), BlockState::AIR, Hand::Main)
    );
}

#[test]
fn a_target_that_is_neither_air_nor_replaceable_is_rejected() {
    let (mut g, mut a) = world(GameMode::Creative);
    stones(&mut g, &a, 1);
    for name in [
        "minecraft:dirt",
        "minecraft:torch",
        "minecraft:oak_fence",
        "minecraft:white_carpet",
    ] {
        put(&mut g, ABOVE, state(name));
        expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Up);
        assert_eq!(g.block_at(ABOVE), Some(state(name)), "{name}");
        put(&mut g, ABOVE, BlockState::AIR);
    }
}

// ---- extension involvement ----

#[test]
fn the_extension_may_change_or_cancel_the_placed_state() {
    let (mut g, mut a, hooks, log) = hooked(GameMode::Survival);
    stones(&mut g, &a, 3);
    hooks.lock().unwrap().set_state = Some(state("minecraft:glass"));
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(state("minecraft:glass")));
    assert_eq!(
        held_stack(&g, &a),
        some_stack("minecraft:stone", 2),
        "the item is still consumed"
    );
    // Cancelled: nothing changes and the client is corrected.
    {
        let mut h = hooks.lock().unwrap();
        h.set_state = None;
        h.cancel = true;
    }
    let above2 = BlockPos::new(3, -59, 0);
    expect_rejected(&mut g, &mut a, Hand::Main, ABOVE, Face::Up);
    assert_eq!(g.block_at(above2), Some(BlockState::AIR));
    assert_eq!(held_stack(&g, &a), some_stack("minecraft:stone", 2));
    assert_eq!(count(&log, "place"), 2);
}

#[test]
fn a_state_the_extension_substitutes_is_checked_against_the_bodies_again() {
    let (mut g, mut a, hooks, _) = hooked(GameMode::Creative);
    let feet = BlockPos::new(0, -60, 0);
    let ground = BlockPos::new(0, -61, 0);
    // A snow layer of two levels has a collision box 0.125 high; one level has none.
    let two = blocks::state_from_properties("minecraft:snow", &[("layers", "2")]).unwrap();
    assert!(!blocks::collision_boxes(two).is_empty());
    assert!(blocks::collision_boxes(state("minecraft:snow")).is_empty());
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:snow", 5),
    );
    hooks.lock().unwrap().set_state = Some(two);
    expect_rejected(&mut g, &mut a, Hand::Main, ground, Face::Up);
    assert_eq!(g.block_at(feet), Some(BlockState::AIR));
    // The item's own state (one level) has no box and can be placed inside the body.
    hooks.lock().unwrap().set_state = None;
    use_on(&a, Hand::Main, ground, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(feet), Some(state("minecraft:snow")));
    // A state outside the registry is refused too.
    put(&mut g, feet, BlockState::AIR);
    hooks.lock().unwrap().set_state = Some(BlockState(blocks::STATE_COUNT));
    expect_rejected(&mut g, &mut a, Hand::Main, ground, Face::Up);
}

// ---- bodies ----

/// Places `name` at the player's feet (the player is `a`, standing at (0.5, -60, 0.5)) and
/// tells whether it was placed.
fn placed_at_feet(name: &str) -> bool {
    let (mut g, a) = world(GameMode::Creative);
    give(&mut g, &a, Slot::Inventory(0), some_stack(name, 1));
    use_on(&a, Hand::Main, BlockPos::new(0, -61, 0), Face::Up);
    step(&mut g);
    g.block_at(BlockPos::new(0, -60, 0)).and_then(blocks::name) == Some(name)
}

#[test]
fn a_block_with_a_collision_box_is_not_placed_into_the_body() {
    for name in [
        "minecraft:stone",
        "minecraft:white_carpet",
        "minecraft:stone_slab",
        "minecraft:oak_fence",
        "minecraft:glass",
    ] {
        let block = items::block_state(item_id(name)).unwrap();
        assert!(!blocks::collision_boxes(block).is_empty(), "{name}");
        assert!(!placed_at_feet(name), "{name}");
    }
}

#[test]
fn a_block_without_a_collision_box_may_be_placed_inside_the_body() {
    for name in [
        "minecraft:torch",
        "minecraft:poppy",
        "minecraft:oak_sapling",
        "minecraft:oak_pressure_plate",
        "minecraft:snow",
    ] {
        let block = items::block_state(item_id(name)).unwrap();
        assert!(blocks::collision_boxes(block).is_empty(), "{name}");
        assert!(placed_at_feet(name), "{name}");
    }
}

#[test]
fn the_box_of_a_block_under_the_feet_only_touches_the_body() {
    let (mut g, a) = world(GameMode::Creative);
    stones(&mut g, &a, 1);
    // Dig out the ground under the player, then put it back: its top is exactly the feet.
    let under = BlockPos::new(0, -61, 0);
    put(&mut g, under, BlockState::AIR);
    use_on(&a, Hand::Main, BlockPos::new(0, -62, 0), Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(under), Some(stone()));
    // One block higher it would be inside the body.
    let (mut g, mut a) = world(GameMode::Creative);
    stones(&mut g, &a, 1);
    expect_rejected(
        &mut g,
        &mut a,
        Hand::Main,
        BlockPos::new(0, -61, 0),
        Face::Up,
    );
}

#[test]
fn the_height_of_the_body_decides_what_is_above_the_head() {
    // Standing: 1.8 high (top at -58.2); a block from y = -58 up is above the head.
    let (mut g, mut a) = world(GameMode::Creative);
    stones(&mut g, &a, 3);
    put(&mut g, BlockPos::new(1, -58, 0), stone());
    put(&mut g, BlockPos::new(1, -59, 0), stone());
    use_on(&a, Hand::Main, BlockPos::new(1, -58, 0), Face::West);
    step(&mut g);
    assert_eq!(
        g.block_at(BlockPos::new(0, -58, 0)),
        Some(stone()),
        "above the head"
    );
    // y = -59 reaches into the body.
    expect_rejected(
        &mut g,
        &mut a,
        Hand::Main,
        BlockPos::new(1, -59, 0),
        Face::West,
    );
}

#[test]
fn a_sneaking_body_is_only_one_and_a_half_blocks_high() {
    // The player floats at y = -59.7: standing the head reaches -57.9 (into the block y = -58),
    // sneaking only -58.2.
    for sneaking in [false, true] {
        let (mut g, mut a) = world(GameMode::Creative);
        stones(&mut g, &a, 1);
        player_mut(&mut g, &a).position.y = -59.7;
        put(&mut g, BlockPos::new(1, -58, 0), stone());
        a.drain();
        if sneaking {
            a.send(ClientAction::SetSneaking(true));
            use_on(&a, Hand::Main, BlockPos::new(1, -58, 0), Face::West);
            step(&mut g);
            assert_eq!(
                g.block_at(BlockPos::new(0, -58, 0)),
                Some(stone()),
                "sneaking"
            );
        } else {
            expect_rejected(
                &mut g,
                &mut a,
                Hand::Main,
                BlockPos::new(1, -58, 0),
                Face::West,
            );
            assert_eq!(g.block_at(BlockPos::new(0, -58, 0)), Some(BlockState::AIR));
        }
    }
}

#[test]
fn another_players_body_blocks_the_placement_and_a_spectator_has_none() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, GameMode::Creative);
    // Bob stands at x = 3.5, in the target column.
    player_mut(&mut g, &b).position.x = 3.5;
    stones(&mut g, &a, 1);
    b.drain();
    expect_rejected(&mut g, &mut a, Hand::Main, GROUND, Face::Up);
    assert_eq!(g.block_at(ABOVE), Some(BlockState::AIR));
    assert!(
        block_changes(&b.drain()).is_empty(),
        "only the actor is corrected"
    );
    // A spectator never blocks.
    set_mode(&mut g, &b, GameMode::Spectator);
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
    // Bob a block away on the other side of the column is fine.
    set_mode(&mut g, &b, GameMode::Survival);
    put(&mut g, ABOVE, BlockState::AIR);
    player_mut(&mut g, &b).position.x = 5.5;
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
}

#[test]
fn a_sneaking_other_player_blocks_only_the_lower_part() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, GameMode::Creative);
    // Bob floats at y = -59.7, standing in the column x = 3: his head (sneaking: -58.2,
    // standing: -57.9) against the block y = -58.
    {
        let bob = player_mut(&mut g, &b);
        bob.position = Position {
            x: 3.5,
            y: -59.7,
            z: 0.5,
        };
        bob.sneaking = true;
    }
    stones(&mut g, &a, 1);
    put(&mut g, BlockPos::new(4, -58, 0), stone());
    use_on(&a, Hand::Main, BlockPos::new(4, -58, 0), Face::West);
    step(&mut g);
    assert_eq!(
        g.block_at(BlockPos::new(3, -58, 0)),
        Some(stone()),
        "his sneaking head is below"
    );
    put(&mut g, BlockPos::new(3, -58, 0), BlockState::AIR);
    player_mut(&mut g, &b).sneaking = false;
    expect_rejected(
        &mut g,
        &mut a,
        Hand::Main,
        BlockPos::new(4, -58, 0),
        Face::West,
    );
}

// ---- chunks, light, gates ----

#[test]
fn a_block_at_a_chunk_border_goes_to_the_right_chunk() {
    let (mut g, mut a) = world(GameMode::Creative);
    stones(&mut g, &a, 1);
    // East: x = 15 -> 16 is the first column of chunk (1, 0).
    player_mut(&mut g, &a).position.x = 13.5;
    put(&mut g, BlockPos::new(15, -60, 0), stone());
    a.drain();
    use_on(&a, Hand::Main, BlockPos::new(15, -60, 0), Face::East);
    step(&mut g);
    assert_eq!(
        block_changes(&a.drain()),
        vec![(BlockPos::new(16, -60, 0), stone())]
    );
    let chunk = g.chunks.get(ChunkPos { x: 1, z: 0 }).unwrap();
    assert_eq!(chunk.get_block(0, -60, 0), stone());
    assert_eq!(
        g.chunks
            .get(ChunkPos { x: 0, z: 0 })
            .unwrap()
            .get_block(15, -60, 1),
        BlockState::AIR
    );
    // West of the origin: x = -1 is the last column of chunk (-1, 0).
    player_mut(&mut g, &a).position.x = 2.5;
    put(&mut g, BlockPos::new(0, -60, 0), stone());
    use_on(&a, Hand::Main, BlockPos::new(0, -60, 0), Face::West);
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(-1, -60, 0)), Some(stone()));
    assert_eq!(
        g.chunks
            .get(ChunkPos { x: -1, z: 0 })
            .unwrap()
            .get_block(15, -60, 0),
        stone()
    );
    // North: z = -1 is the last row of chunk (0, -1).
    put(&mut g, BlockPos::new(2, -60, 0), stone());
    use_on(&a, Hand::Main, BlockPos::new(2, -60, 0), Face::North);
    step(&mut g);
    assert_eq!(
        g.chunks
            .get(ChunkPos { x: 0, z: -1 })
            .unwrap()
            .get_block(2, -60, 15),
        stone()
    );
}

#[test]
fn a_light_emitting_block_sends_a_light_update_after_the_change() {
    let (mut g, mut a) = world(GameMode::Creative);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:glowstone", 1),
    );
    a.drain();
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    let updates = a.drain();
    assert_eq!(
        block_changes(&updates),
        vec![(ABOVE, state("minecraft:glowstone"))]
    );
    assert!(light_updates(&updates).contains(&ABOVE.chunk()));
    let change = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::BlockChange { .. }))
        .unwrap();
    let light = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::LightUpdate(_)))
        .unwrap();
    assert!(change < light);
    let snapshot = updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::LightUpdate(c) if c.pos == ABOVE.chunk() => Some(c.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(snapshot.block_light(3, -60, 0), 15);
}

#[test]
fn placements_per_tick_are_bounded() {
    let (mut g, mut a) = world(GameMode::Creative);
    stones(&mut g, &a, 1);
    let grid: Vec<BlockPos> = (1..=5)
        .flat_map(|x| (-2..=1).map(move |z| BlockPos::new(x, -61, z)))
        .collect();
    assert_eq!(grid.len(), 20);
    a.drain();
    for pos in &grid {
        use_on(&a, Hand::Main, *pos, Face::Up);
    }
    step(&mut g);
    let placed: Vec<bool> = grid
        .iter()
        .map(|p| g.block_at(Face::Up.offset(*p)) == Some(stone()))
        .collect();
    let n = MAX_BLOCK_ACTIONS_PER_TICK as usize;
    assert!(placed[..n].iter().all(|p| *p), "the first ones in order");
    assert!(placed[n..].iter().all(|p| !*p), "the rest is dropped");
    let resent: Vec<_> = block_changes(&a.drain())
        .into_iter()
        .filter(|(_, s)| *s != stone())
        .collect();
    assert_eq!(
        resent.len(),
        2 * (20 - n),
        "clicked and target of each dropped action"
    );
}

#[test]
fn placing_before_the_client_loaded_is_ignored() {
    let mut g = game(4, 4);
    let mut a = join(&mut g, "alice", 2);
    step(&mut g);
    set_mode(&mut g, &a, GameMode::Creative);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:stone", 1),
    );
    a.drain();
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(BlockState::AIR));
    assert!(block_changes(&a.drain()).is_empty());
    a.send(ClientAction::Loaded);
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
}

#[test]
fn the_right_click_event_fires_before_the_placement() {
    let (mut g, a, _hooks, log) = hooked(GameMode::Creative);
    stones(&mut g, &a, 1);
    use_on(&a, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    let events: Vec<String> = entries(&log)
        .into_iter()
        .filter(|e| e.starts_with("interact") || e == "place")
        .collect();
    assert_eq!(
        events,
        vec![
            format!("interact:{:?}", InteractAction::RightClickBlock),
            "place".into()
        ]
    );
}

#[test]
fn flower_pot_uses_both_hands_and_refuses_a_second_plant() {
    let (mut g, a) = world(GameMode::Survival);
    put(&mut g, ABOVE, state("minecraft:flower_pot"));
    give(
        &mut g,
        &a,
        Slot::Inventory(OFFHAND_SLOT),
        some_stack("minecraft:azalea", 2),
    );
    use_on(&a, Hand::Off, ABOVE, Face::Up);
    step(&mut g);
    assert_eq!(
        g.block_at(ABOVE),
        Some(state("minecraft:potted_azalea_bush"))
    );
    assert_eq!(
        player(&g, &a).inventory[usize::from(OFFHAND_SLOT)],
        some_stack("minecraft:azalea", 1)
    );

    use_on(&a, Hand::Off, ABOVE, Face::Up);
    step(&mut g);
    assert_eq!(
        g.block_at(ABOVE),
        Some(state("minecraft:potted_azalea_bush"))
    );
    assert_eq!(
        player(&g, &a).inventory[usize::from(OFFHAND_SLOT)],
        some_stack("minecraft:azalea", 1)
    );

    use_on(&a, Hand::Main, ABOVE, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(state("minecraft:flower_pot")));
    assert_eq!(held_stack(&g, &a), some_stack("minecraft:azalea", 1));
}

#[test]
fn right_click_equips_and_swaps_worn_armor_without_losing_the_stack() {
    use crate::session::HEAD_SLOT;

    let (mut g, a) = world(GameMode::Survival);
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:iron_helmet", 1),
    );
    a.send(ClientAction::UseItem { hand: Hand::Main });
    step(&mut g);
    assert!(held_stack(&g, &a).is_none());
    assert_eq!(
        player(&g, &a).inventory[usize::from(HEAD_SLOT)],
        some_stack("minecraft:iron_helmet", 1)
    );

    give(
        &mut g,
        &a,
        Slot::Inventory(OFFHAND_SLOT),
        some_stack("minecraft:copper_helmet", 1),
    );
    a.send(ClientAction::UseItem { hand: Hand::Off });
    step(&mut g);
    assert_eq!(
        player(&g, &a).inventory[usize::from(OFFHAND_SLOT)],
        some_stack("minecraft:iron_helmet", 1)
    );
    assert_eq!(
        player(&g, &a).inventory[usize::from(HEAD_SLOT)],
        some_stack("minecraft:copper_helmet", 1)
    );
}

#[test]
fn lighting_fire_respects_support_and_wears_the_flint() {
    let (mut g, a) = world(GameMode::Survival);
    let floating_stone = Face::Up.offset(ABOVE);
    put(&mut g, floating_stone, stone());
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        some_stack("minecraft:flint_and_steel", 1),
    );
    use_on(&a, Hand::Main, floating_stone, Face::East);
    step(&mut g);
    assert_eq!(
        g.block_at(Face::East.offset(floating_stone)),
        Some(BlockState::AIR)
    );
    assert_eq!(held_stack(&g, &a).unwrap().damage, 0);

    use_on(&a, Hand::Main, floating_stone, Face::Up);
    step(&mut g);
    assert_eq!(
        g.block_at(Face::Up.offset(floating_stone)),
        Some(state("minecraft:fire"))
    );
    assert_eq!(held_stack(&g, &a).unwrap().damage, 1);
}

#[test]
fn right_click_cycles_the_copper_statue_pose() {
    let (mut g, a) = world(GameMode::Survival);
    let name = "minecraft:waxed_oxidized_copper_golem_statue";
    put(&mut g, ABOVE, state(name));
    for pose in ["sitting", "running", "star", "standing"] {
        use_on(&a, Hand::Main, ABOVE, Face::Up);
        step(&mut g);
        assert_eq!(
            g.block_at(ABOVE),
            composter_data::blocks::state_from_properties(name, &[("copper_golem_pose", pose)])
        );
    }
}

#[test]
fn daylight_detector_samples_time_and_toggles_on_use() {
    let (mut g, c) = world(GameMode::Survival);
    put(&mut g, ABOVE, state("minecraft:daylight_detector"));
    g.console_command("time set noon");
    g.console_command("time pause");
    for _ in 0..20 {
        step(&mut g);
    }
    assert!(blocks::properties(g.block_at(ABOVE).unwrap()).any(|p| p == ("power", "15")));
    use_on(&c, Hand::Main, ABOVE, Face::Up);
    step(&mut g);
    let current = g.block_at(ABOVE).unwrap();
    assert!(blocks::properties(current).any(|p| p == ("power", "0")));
    assert!(blocks::properties(current).any(|p| p == ("inverted", "true")));
    g.console_command("time set midnight");
    for _ in 0..20 {
        step(&mut g);
    }
    assert!(blocks::properties(g.block_at(ABOVE).unwrap()).any(|p| p == ("power", "11")));
}

#[test]
fn adventure_literals_require_the_clicked_support_and_survive_nbt() {
    use crate::game::commands::parse_item_spec;
    let mut stack = parse_item_spec(
        r#"stone[can_place_on=[{blocks:["minecraft:grass_block",sand]},{blocks:gravel}]]"#,
    ).unwrap();
    stack.count = 2;
    let nbt = composter_nbt::Tag::Compound(composter_anvil::item_stack_to_nbt(&stack).unwrap());
    assert_eq!(composter_anvil::item_stack_from_nbt(&nbt), Some(stack.clone()));
    assert!(!stack.stacks_with(&ItemStack::new(stack.item, 2)));
    let (mut g, mut c, hooks, _) = hooked(GameMode::Adventure);
    give(&mut g, &c, Slot::Inventory(0), Some(stack.clone()));
    let other = BlockPos::new(4, -61, 0);
    put(&mut g, other, state("minecraft:dirt"));
    expect_rejected(&mut g, &mut c, Hand::Main, other, Face::Up);
    // The exact same names still may not override the extension or world rules.
    hooks.lock().unwrap().cancel = true;
    expect_rejected(&mut g, &mut c, Hand::Main, GROUND, Face::Up);
    assert_eq!(hooks.lock().unwrap().seen.len(), 1);
    hooks.lock().unwrap().cancel = false;
    g.change_op(uuid::Uuid::from_u128(123), "operator", true);
    expect_rejected(&mut g, &mut c, Hand::Main, GROUND, Face::Up);
    assert_eq!(hooks.lock().unwrap().seen.len(), 1);
    g.change_op(uuid::Uuid::from_u128(123), "operator", false);
    set_mode(&mut g, &c, GameMode::Spectator);
    expect_rejected(&mut g, &mut c, Hand::Main, GROUND, Face::Up);
    set_mode(&mut g, &c, GameMode::Adventure);
    use_on(&c, Hand::Main, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
    stack.count = 1;
    assert_eq!(held_stack(&g, &c), Some(stack));
}

#[test]
fn adventure_unrepresentable_predicates_are_not_broadened() {
    use crate::game::commands::parse_item_spec;
    for value in [
        "{}", "[]", "{blocks:[]}", "{blocks:unknown_stuff}", "{blocks:air}",
        "{blocks:stone,blocks:dirt}", "{blocks:stone,state:{}}", "{blocks:dirt,nbt:{}}",
        "{blocks:'#minecraft:logs'}", "[{blocks:stone},{blocks:gravel,components:{}}]",
    ] {
        assert!(parse_item_spec(&format!("stone[can_break={value}]")).is_err(), "{value}");
    }
    // A valid but unsupported disk predicate likewise grants no permission.
    let mut stack = ItemStack::new(items::id("minecraft:stone").unwrap(), 1);
    let tag = crate::game::commands::nbt::parse_snbt("{blocks:stone,state:{}}").unwrap();
    crate::components::set(&mut stack, crate::adventure::CAN_PLACE, Some(tag));
    assert!(crate::adventure::block_names(&stack, crate::adventure::CAN_PLACE).is_none());
}

#[test]
fn daylight_inversion_not_sampling_emits_a_frequency_eleven_vibration() {
    for mode in [GameMode::Survival, GameMode::Adventure] {
        let (mut g, c) = world(mode);
        let sensor = BlockPos::new(7, -60, 0);
        put(&mut g, ABOVE, state("minecraft:daylight_detector"));
        put(&mut g, sensor, state("minecraft:sculk_sensor"));
        g.console_command("time set noon");
        g.console_command("time pause");
        for _ in 0..25 {
            step(&mut g);
        }
        assert_eq!(g.sculk_analog_output(sensor), Some(0), "automatic daylight");
        use_on(&c, Hand::Main, ABOVE, Face::Up);
        for _ in 0..6 {
            step(&mut g);
        }
        let allowed = mode == GameMode::Survival;
        assert_eq!(
            blocks::properties(g.block_at(ABOVE).unwrap()).any(|p| p == ("inverted", "true")),
            allowed
        );
        assert_eq!(g.sculk_analog_output(sensor), Some(if allowed { 11 } else { 0 }));
    }
}

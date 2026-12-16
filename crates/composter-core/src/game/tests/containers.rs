//! Containers and windows: chest-like blocks, window-only containers, the crafting table, the
//! life of a window (every way it opens and closes) and what the player's slots do meanwhile.
//!
//! Flat world: the grass layer is y = -61, players stand at (0.5, -60, 0.5). `CH` is the block
//! the tests put their container on (3 blocks east, on the grass).

use composter_data::blocks;

use super::*;
use crate::extension::{ContainerId, InventoryOp};
use crate::game::containers::Window;
use crate::session::{ContainerKind, ItemMeta};

const CH: BlockPos = BlockPos::new(3, -60, 0);
const GROUND: BlockPos = BlockPos::new(3, -61, 0);
const ORIGIN: ChunkPos = ChunkPos { x: 0, z: 0 };

const GENERIC3: ContainerKind = ContainerKind::Generic { rows: 3 };

type Stack = Option<ItemStack>;
type Opened = (ContainerKind, String, Option<BlockPos>, Vec<Stack>);

// ---- helpers ----

// Walk around the chest/table at (3, -60, 0), not through its collision box.
fn around_container(c: &Client, from: f64, to: f64) {
    for x in [from, to] {
        c.send(ClientAction::Move {
            position: Some(Position { x, y: -60.0, z: 1.5 }),
            rotation: None,
            on_ground: true,
        });
    }
    c.mv(to);
}

fn api(g: &mut Game) -> &mut dyn CoreApi {
    g
}

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn world(mode: GameMode) -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    (g, c)
}

fn scripted_world(
    mode: GameMode,
    handler: impl FnMut(&mut dyn CoreApi, &mut Event) + Send + 'static,
) -> (Game, Client, Log) {
    let (mut g, log) = scripted(handler);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    (g, c, log)
}

fn put(g: &mut Game, pos: BlockPos, block: &str) {
    assert!(g.set_block(pos, state(block)), "{pos:?} changes");
}

fn use_on(c: &Client, pos: BlockPos, face: Face) {
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos,
        face,
        cursor: [0.5, 0.5, 0.5],
    });
}

/// Right click on the block at `CH` and run the tick.
fn click(g: &mut Game, c: &Client) {
    use_on(c, CH, Face::Up);
    step(g);
}

fn st(name: &str, n: u8) -> Stack {
    some_stack(name, n)
}

fn stone(n: u8) -> Stack {
    st("minecraft:stone", n)
}

fn inv(i: u8) -> Slot {
    Slot::Inventory(i)
}

fn mv(c: &Client, from: Slot, to: Slot, count: u8) {
    c.send(ClientAction::MoveItems { from, to, count });
}

fn container_at(g: &mut Game, pos: BlockPos) -> ContainerId {
    api(g).block_container(pos).expect("a container block")
}

#[test]
fn right_click_opens_the_brewing_stands_five_slots() {
    let mut g = game(4, 4);
    let mut c = loaded(&mut g, "brewer", 2);
    g.set_block(CH, blocks::default_state("minecraft:brewing_stand").unwrap());
    use_on(&c, CH, Face::Up);
    step(&mut g);
    let windows = opened(&c.drain());
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].0, ContainerKind::BrewingStand);
    assert_eq!(windows[0].3.len(), 5);
}

fn fill(g: &mut Game, id: ContainerId, slot: u8, item: Stack) {
    assert!(api(g).set_container_slot(id, slot, item), "slot {slot}");
}

fn contents(g: &mut Game, id: ContainerId) -> Vec<Stack> {
    api(g).container_items(id).expect("container exists")
}

fn opened(updates: &[ViewUpdate]) -> Vec<Opened> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::OpenContainer {
                kind,
                title,
                pos,
                items,
            } => Some((*kind, title.clone(), *pos, items.clone())),
            _ => None,
        })
        .collect()
}

fn lids(updates: &[ViewUpdate]) -> Vec<(BlockPos, bool)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::ContainerLid { pos, open, .. } => Some((*pos, *open)),
            _ => None,
        })
        .collect()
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

fn close_updates(updates: &[ViewUpdate]) -> usize {
    updates
        .iter()
        .filter(|u| matches!(u, ViewUpdate::CloseContainer))
        .count()
}

/// Total of `item` in a player's inventory, cursor and crafting grid.
fn held_total(g: &Game, c: &Client, item: &str) -> u32 {
    let id = item_id(item);
    let p = player(g, c);
    p.inventory
        .iter()
        .chain(std::iter::once(&p.cursor))
        .chain(p.craft.iter())
        .flatten()
        .filter(|s| s.item == id)
        .map(|s| u32::from(s.count))
        .sum()
}

/// Items of `item` lying in the world.
fn lying_total(g: &Game, item: &str) -> u32 {
    let id = item_id(item);
    g.items
        .values()
        .filter(|i| i.stack.item == id)
        .map(|i| u32::from(i.stack.count))
        .sum()
}

fn window_of(g: &Game, c: &Client) -> Option<Window> {
    player(g, c).window
}

/// Survival dig of `pos` with a diamond axe in the first hotbar slot.
fn dig(g: &mut Game, c: &Client, pos: BlockPos) {
    give(g, c, inv(0), st("minecraft:diamond_axe", 1));
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
    for _ in 0..60 {
        step(g);
    }
    c.send(ClientAction::DigFinish {
        pos,
        face: Face::Up,
    });
    step(g);
}

// ---- 1. placing and opening block containers ----

#[test]
fn placing_a_chest_in_survival_consumes_one_and_creates_27_slots() {
    let (mut g, mut c) = world(GameMode::Survival);
    give(&mut g, &c, inv(0), st("minecraft:chest", 2));
    c.drain();
    use_on(&c, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(
        g.block_at(CH).and_then(blocks::name),
        Some("minecraft:chest")
    );
    let slots = g.chunks.container(CH).map(|(items, _)| items.to_vec());
    assert_eq!(slots, Some(vec![None; 27]));
    assert_eq!(slot_of(&g, &c, inv(0)), st("minecraft:chest", 1));
    // The chest is placed but nobody opened it.
    assert!(opened(&c.drain()).is_empty());
    assert_eq!(window_of(&g, &c), None);
}

#[test]
fn a_chest_placed_from_a_named_stack_has_that_title() {
    let (mut g, mut c) = world(GameMode::Survival);
    let mut named = stack("minecraft:chest", 1);
    named.meta = Some(Arc::new(ItemMeta {
        custom_name: Some("Loot".into()),
        ..ItemMeta::default()
    }));
    give(&mut g, &c, inv(0), Some(named));
    use_on(&c, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(0)), None);
    assert_eq!(
        g.chunks.container(CH).and_then(|(_, name)| name),
        Some("Loot")
    );
    c.drain();
    click(&mut g, &c);
    let opens = opened(&c.drain());
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].0, GENERIC3);
    assert_eq!(opens[0].1, "Loot");
    assert_eq!(opens[0].2, Some(CH));
}

#[test]
fn an_unnamed_chest_is_titled_chest() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    click(&mut g, &c);
    let opens = opened(&c.drain());
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].1, "Chest");
    assert_eq!(opens[0].3, vec![None; 27]);
}

#[test]
fn a_chest_with_a_solid_block_on_top_does_not_open_and_the_click_is_consumed() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let above = BlockPos::new(3, -59, 0);
    put(&mut g, above, "minecraft:stone");
    give(&mut g, &c, inv(0), stone(5));
    c.drain();
    use_on(&c, CH, Face::Up);
    step(&mut g);
    assert!(opened(&c.drain()).is_empty());
    assert_eq!(window_of(&g, &c), None);
    // Nothing was placed against the chest although the player held a block item.
    assert_eq!(g.block_at(BlockPos::new(3, -58, 0)), Some(BlockState::AIR));
    assert_eq!(slot_of(&g, &c, inv(0)), stone(5));
    // Other faces: the click is consumed too.
    use_on(&c, CH, Face::West);
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(2, -60, 0)), Some(BlockState::AIR));
    assert_eq!(slot_of(&g, &c, inv(0)), stone(5));
    // Removing the block on top lets it open.
    assert!(g.set_block(above, BlockState::AIR));
    click(&mut g, &c);
    assert_eq!(opened(&c.drain()).len(), 1);
}

#[test]
fn a_barrel_and_a_trapped_chest_open_with_their_titles() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:barrel");
    assert_eq!(
        g.chunks.container(CH).map(|(items, _)| items.len()),
        Some(27)
    );
    click(&mut g, &c);
    let barrel = opened(&c.drain());
    assert_eq!(barrel.len(), 1);
    assert_eq!((barrel[0].0, barrel[0].1.as_str()), (GENERIC3, "Barrel"));
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    c.drain();
    put(&mut g, CH, "minecraft:trapped_chest");
    click(&mut g, &c);
    let trapped = opened(&c.drain());
    assert_eq!(trapped.len(), 1);
    assert_eq!((trapped[0].0, trapped[0].1.as_str()), (GENERIC3, "Chest"));
    assert_eq!(trapped[0].2, Some(CH));
}

#[test]
fn a_sneaking_player_holding_an_item_places_instead_of_opening() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    give(&mut g, &c, inv(0), stone(5));
    c.send(ClientAction::SetSneaking(true));
    step(&mut g);
    c.drain();
    use_on(&c, CH, Face::Up);
    step(&mut g);
    assert!(opened(&c.drain()).is_empty());
    assert_eq!(
        g.block_at(BlockPos::new(3, -59, 0)).and_then(blocks::name),
        Some("minecraft:stone")
    );
    assert_eq!(window_of(&g, &c), None);
}

// ---- 2. opening by right click ----

#[test]
fn a_cancelled_container_open_opens_nothing() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, e| {
        if let Event::ContainerOpen { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    put(&mut g, CH, "minecraft:chest");
    click(&mut g, &c);
    let ups = c.drain();
    assert!(opened(&ups).is_empty());
    assert!(lids(&ups).is_empty());
    assert!(sounds(&ups).is_empty());
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(count(&log, "container_open"), 1);
    assert_eq!(count(&log, "container_close"), 0);
}

#[test]
fn the_open_event_describes_the_container() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, move |_, e| {
        if let Event::ContainerOpen { kind, pos, .. } = e {
            sink.lock().unwrap().push((*kind, *pos));
        }
    });
    put(&mut g, CH, "minecraft:barrel");
    click(&mut g, &c);
    assert_eq!(opened(&c.drain()).len(), 1);
    assert_eq!(*seen.lock().unwrap(), vec![(GENERIC3, CH)]);
}

#[test]
fn an_extension_that_removes_the_block_inside_the_open_event_prevents_the_window() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |api, e| {
        if let Event::ContainerOpen { pos, .. } = e {
            assert!(api.set_block(*pos, BlockState::AIR));
        }
    });
    put(&mut g, CH, "minecraft:chest");
    click(&mut g, &c);
    let ups = c.drain();
    assert!(opened(&ups).is_empty());
    assert!(lids(&ups).is_empty());
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(g.block_at(CH), Some(BlockState::AIR));
    assert_eq!(g.container_count().1, 0);
    assert_eq!(count(&log, "container_close"), 0);
}

#[test]
fn an_extension_that_swaps_the_block_for_a_non_container_in_the_event_gets_no_window() {
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, |api, e| {
        if let Event::ContainerOpen { pos, .. } = e {
            assert!(api.set_block(*pos, state("minecraft:stone")));
        }
    });
    put(&mut g, CH, "minecraft:chest");
    click(&mut g, &c);
    assert!(opened(&c.drain()).is_empty());
    assert_eq!(window_of(&g, &c), None);
}

#[test]
fn an_extension_that_kicks_the_player_in_the_event_gets_no_window() {
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, |api, e| {
        if let Event::ContainerOpen { player, .. } = e {
            api.kick(*player, "no");
        }
    });
    put(&mut g, CH, "minecraft:chest");
    click(&mut g, &c);
    assert!(opened(&c.drain()).is_empty());
}

#[test]
fn opening_sends_the_contents_and_a_lid_and_a_sound_to_the_chunk_viewers_only() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut near = loaded(&mut g, "bob", 2);
    let mut far = loaded(&mut g, "carol", 2);
    far.walk_to(0.5, 300.5);
    settle(&mut g);
    far.drain();
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    fill(&mut g, id, 26, st("minecraft:apple", 3));
    near.drain();
    click(&mut g, &a);
    let ups = a.drain();
    let opens = opened(&ups);
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].3.len(), 27);
    assert_eq!(opens[0].3[0], stone(5));
    assert_eq!(opens[0].3[26], st("minecraft:apple", 3));
    assert_eq!(opens[0].3[1], None);
    assert_eq!(lids(&ups), vec![(CH, true)]);
    assert_eq!(sounds(&ups), vec!["minecraft:block.chest.open".to_string()]);
    // The other player in the chunk sees and hears it, without a window.
    let ups = near.drain();
    assert!(opened(&ups).is_empty());
    assert_eq!(lids(&ups), vec![(CH, true)]);
    assert_eq!(sounds(&ups), vec!["minecraft:block.chest.open".to_string()]);
    // The player far away gets neither.
    let ups = far.drain();
    assert!(lids(&ups).is_empty());
    assert!(sounds(&ups).is_empty());
    assert_eq!(api(&mut g).container_viewers(id), vec![a.uuid]);
}

#[test]
fn the_lid_moves_only_for_the_first_open_and_the_last_close() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    put(&mut g, CH, "minecraft:chest");
    click(&mut g, &a);
    a.drain();
    b.drain();
    click(&mut g, &b);
    let (ua, ub) = (a.drain(), b.drain());
    assert_eq!(opened(&ub).len(), 1);
    assert!(
        lids(&ua).is_empty() && lids(&ub).is_empty(),
        "second viewer"
    );
    assert!(sounds(&ua).is_empty() && sounds(&ub).is_empty());
    // The first one leaves: the lid stays.
    a.send(ClientAction::CloseContainer);
    step(&mut g);
    assert!(lids(&a.drain()).is_empty());
    assert!(lids(&b.drain()).is_empty());
    assert_eq!(window_of(&g, &a), None);
    // The last one leaves: lid and sound for everybody in the chunk.
    b.send(ClientAction::CloseContainer);
    step(&mut g);
    for ups in [a.drain(), b.drain()] {
        assert_eq!(lids(&ups), vec![(CH, false)]);
        assert_eq!(
            sounds(&ups),
            vec!["minecraft:block.chest.close".to_string()]
        );
    }
    // A barrel makes its own sounds.
    put(&mut g, CH, "minecraft:barrel");
    click(&mut g, &a);
    assert_eq!(
        sounds(&a.drain()),
        vec!["minecraft:block.barrel.open".to_string()]
    );
    a.send(ClientAction::CloseContainer);
    step(&mut g);
    assert_eq!(
        sounds(&a.drain()),
        vec!["minecraft:block.barrel.close".to_string()]
    );
}

#[test]
fn a_container_slot_exists_only_while_a_container_is_open() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    // Not open yet: the slot does not exist.
    mv(&c, Slot::Container(0), inv(9), 5);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(9)), None);
    assert_eq!(contents(&mut g, id)[0], stone(5));
    assert_eq!(api(&mut g).slot(c.uuid, Slot::Container(0)), None);
    click(&mut g, &c);
    c.drain();
    assert_eq!(api(&mut g).slot(c.uuid, Slot::Container(0)), Some(stone(5)));
    mv(&c, Slot::Container(0), inv(9), 5);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(9)), stone(5));
    // Closed again: back to rejected.
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    c.drain();
    mv(&c, inv(9), Slot::Container(0), 5);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(9)), stone(5));
    assert_eq!(contents(&mut g, id)[0], None);
    assert_eq!(api(&mut g).slot(c.uuid, Slot::Container(0)), None);
}

#[test]
fn nothing_opens_out_of_reach_or_in_spectator_mode() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    around_container(&c, 0.5, 8.5);
    c.mv(12.5);
    step(&mut g);
    c.drain();
    click(&mut g, &c);
    assert!(opened(&c.drain()).is_empty());
    c.mv(4.5);
    around_container(&c, 4.5, 0.5);
    step(&mut g);
    set_mode(&mut g, &c, GameMode::Spectator);
    c.drain();
    click(&mut g, &c);
    assert!(opened(&c.drain()).is_empty());
    assert_eq!(window_of(&g, &c), None);
}

// ---- 3. two viewers ----

#[test]
fn a_change_by_one_viewer_is_sent_to_both() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 3, stone(7));
    click(&mut g, &a);
    click(&mut g, &b);
    a.drain();
    b.drain();
    mv(&a, Slot::Container(3), inv(9), 4);
    step(&mut g);
    let (ua, ub) = (a.drain(), b.drain());
    let want = (Slot::Container(3), stone(3));
    assert!(set_slots(&ua).contains(&want), "{ua:?}");
    assert!(set_slots(&ub).contains(&want), "{ub:?}");
    assert!(set_slots(&ua).contains(&(inv(9), stone(4))));
    // Nothing of a's inventory goes to b.
    assert!(
        set_slots(&ub)
            .iter()
            .all(|(s, _)| matches!(s, Slot::Container(_)))
    );
    // An API change reaches both at once.
    assert!(api(&mut g).set_container_slot(id, 5, st("minecraft:apple", 2)));
    let want = (Slot::Container(5), st("minecraft:apple", 2));
    assert!(set_slots(&a.drain()).contains(&want));
    assert!(set_slots(&b.drain()).contains(&want));
}

#[test]
fn two_viewers_racing_for_one_stack_get_it_exactly_once() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &a);
    click(&mut g, &b);
    a.drain();
    b.drain();
    mv(&a, Slot::Container(0), inv(9), 5);
    mv(&b, Slot::Container(0), inv(9), 5);
    step(&mut g);
    let a_has = held_total(&g, &a, "minecraft:stone");
    let b_has = held_total(&g, &b, "minecraft:stone");
    assert_eq!(a_has + b_has, 5, "conserved: {a_has} + {b_has}");
    assert!(a_has == 5 || b_has == 5, "exactly one gets it");
    assert_eq!(contents(&mut g, id)[0], None);
    assert_eq!(lying_total(&g, "minecraft:stone"), 0);
    let (ua, ub) = (a.drain(), b.drain());
    let (loser, ups) = if a_has == 5 { (&b, ub) } else { (&a, ua) };
    // The loser is told the true (empty) slot and its own unchanged one.
    let sent = set_slots(&ups);
    assert!(sent.contains(&(Slot::Container(0), None)), "{sent:?}");
    assert!(sent.contains(&(inv(9), None)), "{sent:?}");
    assert_eq!(slot_of(&g, loser, inv(9)), None);
    // Both still have the window open.
    assert_eq!(api(&mut g).container_viewers(id).len(), 2);
}

// ---- 4. moves, swaps, drops ----

#[test]
fn items_move_swap_and_drop_between_container_and_inventory() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    fill(&mut g, id, 1, st("minecraft:apple", 2));
    click(&mut g, &c);
    c.drain();
    // Partial move out.
    mv(&c, Slot::Container(0), inv(9), 3);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[0], stone(2));
    assert_eq!(slot_of(&g, &c, inv(9)), stone(3));
    // Merge back into the stack, then into an empty container slot.
    mv(&c, inv(9), Slot::Container(0), 3);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[0], stone(5));
    mv(&c, Slot::Container(0), Slot::Container(7), 2);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[7], stone(2));
    // Through the cursor ("pick up, put down").
    mv(&c, Slot::Container(7), Slot::Cursor, 2);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), stone(2));
    mv(&c, Slot::Cursor, inv(10), 2);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(10)), stone(2));
    assert_eq!(contents(&mut g, id)[7], None);
    // Swap with an inventory slot (either may be empty).
    give(&mut g, &c, inv(0), st("minecraft:stick", 4));
    c.send(ClientAction::SwapItems {
        a: Slot::Container(1),
        b: inv(0),
    });
    step(&mut g);
    assert_eq!(contents(&mut g, id)[1], st("minecraft:stick", 4));
    assert_eq!(slot_of(&g, &c, inv(0)), st("minecraft:apple", 2));
    c.send(ClientAction::SwapItems {
        a: Slot::Container(20),
        b: inv(0),
    });
    step(&mut g);
    assert_eq!(contents(&mut g, id)[20], st("minecraft:apple", 2));
    assert_eq!(slot_of(&g, &c, inv(0)), None);
    // Drop from the container into the world.
    c.send(ClientAction::DropItems {
        from: Slot::Container(0),
        count: 2,
    });
    step(&mut g);
    assert_eq!(contents(&mut g, id)[0], stone(1));
    assert_eq!(lying_total(&g, "minecraft:stone"), 2);
    // A move onto a different item does not merge: rejected, truth resent.
    c.drain();
    mv(&c, Slot::Container(1), Slot::Container(0), 4);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[0], stone(1));
    assert_eq!(contents(&mut g, id)[1], st("minecraft:stick", 4));
    let sent = set_slots(&c.drain());
    assert!(sent.contains(&(Slot::Container(0), stone(1))), "{sent:?}");
    assert!(sent.contains(&(Slot::Container(1), st("minecraft:stick", 4))));
}

#[test]
fn furnaces_cook_vanilla_recipes_in_shared_windows_at_each_deadline() {
    use crate::session::FurnaceKind::*;

    assert_eq!(composter_data::recipes::cooking_recipes().len(), 116);
    for (kind, name, input, output, deadline, burn) in [
        (Furnace, "furnace", "raw_iron", "iron_ingot", 200, 1600),
        (Smoker, "smoker", "porkchop", "cooked_porkchop", 100, 800),
        (
            BlastFurnace,
            "blast_furnace",
            "raw_iron",
            "iron_ingot",
            100,
            800,
        ),
    ] {
        let (mut g, mut first) = world(GameMode::Survival);
        let mut second = loaded(&mut g, "bob", 2);
        put(&mut g, CH, &format!("minecraft:{name}"));
        let id = container_at(&mut g, CH);
        click(&mut g, &first);
        click(&mut g, &second);
        for client in [&mut first, &mut second] {
            assert!(matches!(
                opened(&client.drain()).as_slice(),
                [(ContainerKind::Furnace(opened), _, Some(CH), slots)]
                    if *opened == kind && slots == &[None, None, None]
            ));
        }
        let input = st(&format!("minecraft:{input}"), 1);
        let output = st(&format!("minecraft:{output}"), 1);
        give(&mut g, &first, inv(0), input.clone());
        give(&mut g, &first, inv(1), st("minecraft:coal", 1));
        give(&mut g, &first, inv(2), st("minecraft:apple", 1));
        mv(&first, inv(2), Slot::Container(2), 1);
        mv(&first, inv(2), Slot::Container(1), 1);
        mv(&first, inv(0), Slot::Container(0), 1);
        mv(&first, inv(1), Slot::Container(1), 1);
        step(&mut g);
        assert_eq!(slot_of(&g, &first, inv(2)), st("minecraft:apple", 1));
        assert_eq!(contents(&mut g, id), [input, None, None]);
        assert!(blocks::properties(g.block_at(CH).unwrap()).any(|p| p == ("lit", "true")));
        for client in [&mut first, &mut second] {
            assert!(client.drain().iter().any(|u| matches!(
                u,
                ViewUpdate::FurnaceProgress { burn: lit, burn_total, cook: 1, cook_total }
                    if *lit == burn && *burn_total == burn && *cook_total == deadline
            )));
        }
        for _ in 1..deadline - 1 {
            step(&mut g);
        }
        assert_eq!(contents(&mut g, id)[2], None);
        first.drain();
        second.drain();
        step(&mut g);
        assert_eq!(contents(&mut g, id), [None, None, output.clone()]);
        assert!(set_slots(&first.drain()).contains(&(Slot::Container(2), output.clone())));
        assert!(set_slots(&second.drain()).contains(&(Slot::Container(2), output.clone())));
        mv(&second, Slot::Container(2), inv(0), 1);
        step(&mut g);
        assert_eq!(slot_of(&g, &second, inv(0)), output);
        assert!(set_slots(&first.drain()).contains(&(Slot::Container(2), None)));
        for _ in deadline..burn {
            step(&mut g);
        }
        assert!(blocks::properties(g.block_at(CH).unwrap()).any(|p| p == ("lit", "false")));
    }
}

#[test]
fn furnace_anvil_restart_resumes_active_progress_without_a_window() {
    use composter_anvil::{AnvilStateStorage, AnvilStorage};

    let dir = std::env::temp_dir().join(format!(
        "composter-furnace-{}-{}",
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
    let initial = {
        let mut g = open();
        let _first = loaded(&mut g, "alice", 2);
        put(&mut g, CH, "minecraft:furnace");
        let id = container_at(&mut g, CH);
        fill(&mut g, id, 0, st("minecraft:wet_sponge", 1));
        fill(&mut g, id, 1, st("minecraft:lava_bucket", 1));
        assert_eq!(g.furnace(CH).unwrap().cook, 0);
        step(&mut g);
        assert_eq!(g.furnace(CH).unwrap().cook, 1, "{:?}", g.furnace(CH));
        assert_eq!(contents(&mut g, id)[1], st("minecraft:bucket", 1));
        for _ in 1..49 {
            step(&mut g);
        }
        let furnace = g.furnace(CH).unwrap().clone();
        assert_eq!(furnace.cook, 49, "{furnace:?}");
        assert_eq!(contents(&mut g, id)[1], st("minecraft:bucket", 1));
        g.shutdown("restart");
        furnace
    };
    {
        let mut g = open();
        g.chunks.acquire(CH.chunk());
        assert!(g.chunks.ensure(CH.chunk()));
        assert_eq!(g.furnace(CH).unwrap(), &initial);
        for _ in initial.cook..199 {
            step(&mut g);
        }
        assert_eq!(g.furnace(CH).unwrap().cook, 199);
        step(&mut g);
        let id = container_at(&mut g, CH);
        assert_eq!(
            contents(&mut g, id),
            [
                None,
                st("minecraft:water_bucket", 1),
                st("minecraft:sponge", 1),
            ]
        );
        g.shutdown("done");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn shulker_boxes_share_slots_refuse_nesting_and_keep_items_when_replaced() {
    let (mut g, mut c) = world(GameMode::Creative);
    let mut variants = 0;
    for item in 0..composter_data::items::ITEM_COUNT {
        if composter_data::items::is_shulker_box(item) {
            let block = composter_data::items::block_state(item).unwrap();
            assert_eq!(
                blocks::block_entity_type(block),
                Some("minecraft:shulker_box")
            );
            variants += 1;
        }
    }
    assert_eq!(variants, 17);
    let facing_up =
        blocks::state_from_properties("minecraft:purple_shulker_box", &[("facing", "up")]).unwrap();
    assert!(g.set_block(CH, facing_up));
    let above = Face::Up.offset(CH);
    put(&mut g, above, "minecraft:stone");
    click(&mut g, &c);
    assert!(opened(&c.drain()).is_empty());
    assert!(g.set_block(above, BlockState::AIR));
    click(&mut g, &c);
    assert!(matches!(opened(&c.drain()).as_slice(),
        [(ContainerKind::ShulkerBox { facing: Face::Up }, _, Some(CH), slots)] if slots.len() == 27
    ));
    let id = container_at(&mut g, CH);
    give(&mut g, &c, inv(0), st("minecraft:shulker_box", 1));
    give(&mut g, &c, inv(1), st("minecraft:diamond", 12));
    mv(&c, inv(0), Slot::Container(12), 1);
    mv(&c, inv(1), Slot::Container(26), 12);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[12], None);
    assert_eq!(slot_of(&g, &c, inv(0)), st("minecraft:shulker_box", 1));
    assert_eq!(contents(&mut g, id)[26], st("minecraft:diamond", 12));
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    c.send(ClientAction::DigStart {
        pos: CH,
        face: Face::Up,
    });
    step(&mut g);
    assert_eq!(g.block_at(CH), Some(BlockState::AIR));
    assert_eq!(g.items.len(), 1);
    let (entity_id, entity) = g.items.iter().next().unwrap();
    let portable = entity.stack.clone();
    assert_eq!(portable.item, item_id("minecraft:purple_shulker_box"));
    assert_eq!(
        portable.meta.as_ref().unwrap().container.as_ref().unwrap()[26],
        st("minecraft:diamond", 12)
    );
    let entity_id = *entity_id;
    g.items.remove(&entity_id);
    set_mode(&mut g, &c, GameMode::Survival);
    give(&mut g, &c, inv(0), Some(portable));
    use_on(&c, GROUND, Face::Up);
    step(&mut g);
    click(&mut g, &c);
    assert_eq!(slot_of(&g, &c, inv(0)), None);
    let id = container_at(&mut g, CH);
    assert_eq!(contents(&mut g, id)[26], st("minecraft:diamond", 12));
}

#[test]
fn a_move_into_a_full_container_stack_or_from_an_empty_slot_is_rejected() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(64));
    click(&mut g, &c);
    give(&mut g, &c, inv(9), stone(1));
    c.drain();
    mv(&c, inv(9), Slot::Container(0), 1);
    mv(&c, Slot::Container(4), inv(10), 1);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[0], stone(64));
    assert_eq!(slot_of(&g, &c, inv(9)), stone(1));
    assert_eq!(slot_of(&g, &c, inv(10)), None);
}

#[test]
fn a_cancelled_inventory_action_leaves_the_container_alone_and_resends_it() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, e| {
        if let Event::InventoryAction { cancelled, .. } = e {
            *cancelled = true;
        }
    });
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    c.drain();
    mv(&c, Slot::Container(0), inv(9), 5);
    step(&mut g);
    assert_eq!(count(&log, "inventory"), 1);
    assert_eq!(contents(&mut g, id)[0], stone(5));
    assert_eq!(slot_of(&g, &c, inv(9)), None);
    let sent = set_slots(&c.drain());
    assert!(sent.contains(&(Slot::Container(0), stone(5))), "{sent:?}");
    assert!(sent.contains(&(inv(9), None)), "{sent:?}");
}

#[test]
fn the_inventory_event_describes_a_container_move() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, move |_, e| {
        if let Event::InventoryAction { op, .. } = e {
            sink.lock().unwrap().push(op.clone());
        }
    });
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 2, stone(5));
    click(&mut g, &c);
    c.drain();
    mv(&c, Slot::Container(2), inv(9), 4);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(9)), stone(4));
    assert_eq!(
        *seen.lock().unwrap(),
        vec![InventoryOp::Move {
            from: Slot::Container(2),
            to: inv(9),
            count: 4
        }]
    );
}

#[test]
fn an_extension_that_empties_the_container_slot_in_the_event_makes_the_move_fail() {
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, |api, e| {
        if let Event::InventoryAction {
            player,
            op:
                InventoryOp::Move {
                    from: Slot::Container(n),
                    ..
                },
            ..
        } = e
        {
            let id = api.open_container_of(*player).expect("window open");
            assert!(api.set_container_slot(id, *n, None));
        }
    });
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    c.drain();
    mv(&c, Slot::Container(0), inv(9), 5);
    step(&mut g);
    // The extension removed the stack; the move is validated again and finds nothing to move:
    // nothing is created out of thin air.
    assert_eq!(contents(&mut g, id)[0], None);
    assert_eq!(slot_of(&g, &c, inv(9)), None);
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 0);
    let sent = set_slots(&c.drain());
    assert!(sent.contains(&(Slot::Container(0), None)), "{sent:?}");
}

#[test]
fn an_extension_that_empties_the_container_slot_in_the_event_makes_the_drop_fail() {
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, |api, e| {
        if let Event::InventoryAction {
            player,
            op:
                InventoryOp::Drop {
                    from: Slot::Container(n),
                    ..
                },
            ..
        } = e
        {
            let id = api.open_container_of(*player).expect("window open");
            assert!(api.set_container_slot(id, *n, None));
        }
    });
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    c.drain();
    c.send(ClientAction::DropItems {
        from: Slot::Container(0),
        count: 5,
    });
    step(&mut g);
    assert_eq!(contents(&mut g, id)[0], None);
    assert!(g.items.is_empty(), "nothing dropped from an emptied slot");
}

#[test]
fn an_extension_that_fills_the_destination_in_the_event_makes_the_move_fail() {
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, |api, e| {
        if let Event::InventoryAction {
            player,
            op: InventoryOp::Move { to, .. },
            ..
        } = e
        {
            // A different item in the destination: the stack no longer fits there.
            assert!(api.set_slot(
                *player,
                *to,
                Some(ItemStack::new(item_id("minecraft:dirt"), 1))
            ));
        }
    });
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    c.drain();
    mv(&c, Slot::Container(0), inv(9), 5);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[0], stone(5));
    assert_eq!(slot_of(&g, &c, inv(9)), st("minecraft:dirt", 1));
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 0);
}

#[test]
fn an_extension_that_closes_the_window_in_the_event_makes_the_action_fail() {
    let (mut g, mut c, _) = scripted_world(GameMode::Survival, |api, e| {
        if let Event::InventoryAction { player, .. } = e {
            api.close_container(*player);
        }
    });
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    c.drain();
    mv(&c, Slot::Container(0), inv(9), 5);
    step(&mut g);
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(contents(&mut g, id)[0], stone(5));
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 0);
}

#[test]
fn out_of_range_container_slots_are_rejected_in_window_containers() {
    for rows in [1u8, 3, 6] {
        let (mut g, mut c) = world(GameMode::Survival);
        let id = api(&mut g).create_container(rows, "Test").expect("created");
        let size = rows * 9;
        for s in 0..size {
            fill(&mut g, id, s, st("minecraft:apple", 1));
        }
        assert!(api(&mut g).open_container(c.uuid, id));
        give(&mut g, &c, inv(0), stone(5));
        c.drain();
        for bad in [size, 255] {
            mv(&c, Slot::Container(bad), inv(9), 1);
            mv(&c, inv(0), Slot::Container(bad), 5);
            c.send(ClientAction::SwapItems {
                a: inv(0),
                b: Slot::Container(bad),
            });
            c.send(ClientAction::DropItems {
                from: Slot::Container(bad),
                count: 1,
            });
            step(&mut g);
            assert_eq!(slot_of(&g, &c, inv(0)), stone(5), "rows {rows}, slot {bad}");
            assert_eq!(slot_of(&g, &c, inv(9)), None);
            assert!(g.items.is_empty());
            let items = contents(&mut g, id);
            assert_eq!(items.len(), usize::from(size));
            assert!(items.iter().all(|s| *s == st("minecraft:apple", 1)));
            assert_eq!(api(&mut g).slot(c.uuid, Slot::Container(bad)), None);
            assert!(!api(&mut g).set_slot(c.uuid, Slot::Container(bad), stone(1)));
            c.drain();
        }
        // The last slot exists: a different item does not merge, a swap works.
        mv(&c, inv(0), Slot::Container(size - 1), 5);
        step(&mut g);
        assert_eq!(slot_of(&g, &c, inv(0)), stone(5));
        c.send(ClientAction::SwapItems {
            a: inv(0),
            b: Slot::Container(size - 1),
        });
        step(&mut g);
        assert_eq!(contents(&mut g, id)[usize::from(size) - 1], stone(5));
        assert_eq!(slot_of(&g, &c, inv(0)), st("minecraft:apple", 1));
    }
}

#[test]
fn out_of_range_container_slots_are_rejected_in_a_block_chest() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    click(&mut g, &c);
    give(&mut g, &c, inv(0), stone(5));
    c.drain();
    for bad in [27u8, 54, 255] {
        mv(&c, inv(0), Slot::Container(bad), 5);
        c.send(ClientAction::SwapItems {
            a: inv(0),
            b: Slot::Container(bad),
        });
        step(&mut g);
        assert_eq!(slot_of(&g, &c, inv(0)), stone(5), "slot {bad}");
        assert_eq!(contents(&mut g, id), vec![None; 27]);
    }
    mv(&c, inv(0), Slot::Container(26), 5);
    step(&mut g);
    assert_eq!(contents(&mut g, id)[26], stone(5));
}

#[test]
fn container_slots_are_rejected_in_a_crafting_table_window() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    give(&mut g, &c, inv(0), stone(5));
    c.drain();
    mv(&c, inv(0), Slot::Container(0), 5);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(0)), stone(5));
    assert_eq!(api(&mut g).slot(c.uuid, Slot::Container(0)), None);
}

// ---- 5. closing ----

#[test]
fn the_client_closing_returns_the_cursor_fires_the_event_and_closes_the_lid() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, _| {});
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    mv(&c, Slot::Container(0), Slot::Cursor, 5);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), stone(5));
    c.drain();
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    let ups = c.drain();
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), None);
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 5);
    assert_eq!(close_updates(&ups), 0, "the client closed it itself");
    assert_eq!(lids(&ups), vec![(CH, false)]);
    assert!(api(&mut g).container_viewers(id).is_empty());
    assert_eq!(api(&mut g).open_container_of(c.uuid), None);
    // The container itself keeps its (now empty) slot.
    assert_eq!(contents(&mut g, id)[0], None);
}

#[test]
fn a_close_without_a_window_still_fires_the_event_and_returns_the_cursor() {
    let (mut g, c, log) = scripted_world(GameMode::Survival, |_, _| {});
    give(&mut g, &c, Slot::Cursor, stone(3));
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), None);
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 3);
}

#[test]
fn a_chest_broken_by_a_player_closes_other_viewers_and_drops_its_items() {
    let (mut g, log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, GameMode::Survival);
    set_mode(&mut g, &b, GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    // Content in several slots: distinct items so that no dropped stack merges with another.
    let names = [
        "minecraft:stone",
        "minecraft:apple",
        "minecraft:stick",
        "minecraft:coal",
        "minecraft:bread",
        "minecraft:dirt",
    ];
    let mut expected = 0u32;
    for (n, name) in names.iter().enumerate() {
        let count = 3 + n as u8;
        fill(&mut g, id, n as u8 * 4, st(name, count));
        expected += u32::from(count);
    }
    click(&mut g, &b);
    // b holds one of the stacks on its cursor.
    mv(&b, Slot::Container(0), Slot::Cursor, 3);
    step(&mut g);
    assert_eq!(slot_of(&g, &b, Slot::Cursor), stone(3));
    a.drain();
    b.drain();
    let closes_before = count(&log, "container_close");
    dig(&mut g, &a, CH);
    assert_eq!(g.block_at(CH), Some(BlockState::AIR), "broken");
    let ups = b.drain();
    assert_eq!(close_updates(&ups), 1);
    assert_eq!(count(&log, "container_close"), closes_before + 1);
    assert_eq!(window_of(&g, &b), None);
    assert_eq!(slot_of(&g, &b, Slot::Cursor), None);
    assert_eq!(held_total(&g, &b, "minecraft:stone"), 3, "cursor came back");
    // The rest of the content lies in the world; the chest block itself dropped too.
    let lying: u32 = names.iter().map(|n| lying_total(&g, n)).sum();
    assert_eq!(lying, expected - 3);
    assert_eq!(lying_total(&g, "minecraft:chest"), 1);
    assert_eq!(api(&mut g).container_items(id), None, "the id died");
    assert_eq!(g.container_count().1, 0);
    assert!(g.chunks.container(CH).is_none());
}

#[test]
fn a_container_replaced_by_the_extension_closes_viewers_and_loses_its_items() {
    let (mut g, log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &a, GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    fill(&mut g, id, 9, st("minecraft:apple", 2));
    click(&mut g, &a);
    mv(&a, Slot::Container(9), Slot::Cursor, 2);
    step(&mut g);
    a.drain();
    assert!(api(&mut g).set_block(CH, state("minecraft:stone")));
    let ups = a.drain();
    assert_eq!(close_updates(&ups), 1);
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(window_of(&g, &a), None);
    assert_eq!(held_total(&g, &a, "minecraft:apple"), 2, "cursor returned");
    assert!(g.items.is_empty(), "the contents are lost, not dropped");
    assert_eq!(api(&mut g).container_items(id), None);
    assert!(g.chunks.container(CH).is_none());
}

#[test]
fn swapping_a_chest_for_another_container_kind_closes_the_old_window() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    c.drain();
    assert!(api(&mut g).set_block(CH, state("minecraft:barrel")));
    assert_eq!(close_updates(&c.drain()), 1);
    assert_eq!(api(&mut g).container_items(id), None);
    let new = container_at(&mut g, CH);
    assert_ne!(new, id);
    assert_eq!(contents(&mut g, new), vec![None; 27]);
}

#[test]
fn walking_nine_blocks_away_closes_the_window_at_the_next_tick() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, _| {});
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    mv(&c, Slot::Container(0), Slot::Cursor, 5);
    step(&mut g);
    c.drain();
    // Eye-to-box distance 7.5: still valid.
    around_container(&c, 0.5, 8.5);
    c.mv(10.5);
    step(&mut g);
    assert_eq!(api(&mut g).open_container_of(c.uuid), Some(id));
    assert_eq!(close_updates(&c.drain()), 0);
    // 9.5 blocks: gone.
    c.mv(13.5);
    step(&mut g);
    assert_eq!(close_updates(&c.drain()), 1);
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 5);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), None);
    assert_eq!(contents(&mut g, id)[0], None);
}

#[test]
fn an_api_opened_block_container_survives_distance_but_not_its_chunk() {
    let storage = MemStorage::default();
    let (script, log) = script(|_, _| {});
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    g.set_extension(Some(Box::new(script)));
    g.start_extension();
    let mut a = loaded(&mut g, "alice", 2);
    put(&mut g, CH, "minecraft:chest");
    let old = container_at(&mut g, CH);
    fill(&mut g, old, 2, st("minecraft:diamond", 7));
    assert!(api(&mut g).open_container(a.uuid, old));
    a.drain();
    // Far from the block but the chunk is still in view: the window stays.
    around_container(&a, 0.5, 8.5);
    a.walk_to(8.5, 20.5);
    step(&mut g);
    assert_eq!(api(&mut g).open_container_of(a.uuid), Some(old));
    // Far enough that the chunk loses its viewer and is evicted.
    a.walk_to(20.5, 500.5);
    let mut n = 0;
    while g.chunks.is_loaded(ORIGIN) {
        step(&mut g);
        n += 1;
        assert!(n < 200, "the chunk is evicted");
    }
    assert!(close_updates(&a.drain()) >= 1);
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(api(&mut g).container_items(old), None);
    assert_eq!(api(&mut g).open_container_of(a.uuid), None);
    assert!(!api(&mut g).open_container(a.uuid, old));
    assert!(storage.saved(0, 0) >= 1);
    // Back: a new id, the same items.
    let new = container_at(&mut g, CH);
    assert_ne!(new, old);
    assert_eq!(contents(&mut g, new)[2], st("minecraft:diamond", 7));
    assert_eq!(
        api(&mut g).container_items(old),
        None,
        "ids are never reused"
    );
    assert_eq!(container_at(&mut g, CH), new, "stable while loaded");
}

#[test]
fn becoming_a_spectator_closes_the_window_and_returns_the_cursor() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, _| {});
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    mv(&c, Slot::Container(0), Slot::Cursor, 5);
    step(&mut g);
    c.drain();
    assert!(api(&mut g).set_game_mode(c.uuid, GameMode::Spectator));
    assert_eq!(close_updates(&c.drain()), 1);
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 5);
    assert!(api(&mut g).container_viewers(id).is_empty());
}

#[test]
fn leaving_closes_the_window_before_the_quit_event() {
    let (mut g, log) = scripted(|_, _| {});
    let mut a = loaded(&mut g, "alice", 2);
    let b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    click(&mut g, &a);
    click(&mut g, &b);
    a.drain();
    a.send(ClientAction::Disconnected);
    step(&mut g);
    let log = entries(&log);
    let close = log
        .iter()
        .position(|e| e == "container_close")
        .expect("closed");
    let quit = log.iter().position(|e| e == "quit").expect("quit");
    assert!(close < quit, "{log:?}");
    assert_eq!(api(&mut g).container_viewers(id), vec![b.uuid]);
    b.send(ClientAction::Disconnected);
    step(&mut g);
    assert!(api(&mut g).container_viewers(id).is_empty());
}

#[test]
fn the_last_viewer_leaving_closes_the_lid_for_the_others() {
    let mut g = game(4, 4);
    let a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    put(&mut g, CH, "minecraft:chest");
    click(&mut g, &a);
    b.drain();
    a.send(ClientAction::Disconnected);
    step(&mut g);
    assert_eq!(lids(&b.drain()), vec![(CH, false)]);
}

#[test]
fn opening_a_second_container_closes_the_first_with_an_event() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, move |_, e| {
        if let Event::ContainerClose { container, .. } = e {
            sink.lock().unwrap().push(*container);
        }
    });
    put(&mut g, CH, "minecraft:chest");
    let chest = container_at(&mut g, CH);
    let other = api(&mut g).create_container(2, "Other").unwrap();
    fill(&mut g, chest, 0, stone(5));
    click(&mut g, &c);
    mv(&c, Slot::Container(0), Slot::Cursor, 5);
    step(&mut g);
    c.drain();
    assert!(api(&mut g).open_container(c.uuid, other));
    let ups = c.drain();
    assert_eq!(count(&log, "container_close"), 1);
    assert_eq!(*seen.lock().unwrap(), vec![Some(chest)]);
    assert_eq!(close_updates(&ups), 0, "the new window replaces the old");
    let opens = opened(&ups);
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].0, ContainerKind::Generic { rows: 2 });
    assert_eq!(opens[0].1, "Other");
    assert_eq!(opens[0].2, None);
    assert_eq!(lids(&ups), vec![(CH, false)], "the chest closes its lid");
    assert_eq!(api(&mut g).open_container_of(c.uuid), Some(other));
    assert!(api(&mut g).container_viewers(chest).is_empty());
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 5, "cursor returned");
    // Re-opening the same one fires the event again too.
    assert!(api(&mut g).open_container(c.uuid, other));
    assert_eq!(count(&log, "container_close"), 2);
    assert_eq!(seen.lock().unwrap()[1], Some(other));
}

#[test]
fn a_dead_or_unknown_container_cannot_be_opened() {
    let (mut g, c) = world(GameMode::Survival);
    let id = api(&mut g).create_container(1, "x").unwrap();
    assert!(api(&mut g).remove_container(id));
    assert!(!api(&mut g).open_container(c.uuid, id));
    assert!(!api(&mut g).open_container(c.uuid, ContainerId(9999)));
    assert!(!api(&mut g).open_container(Uuid::from_u128(0xdead), id));
    assert_eq!(window_of(&g, &c), None);
}

// ---- 6. window-only containers ----

#[test]
fn window_containers_have_one_to_six_rows() {
    let (mut g, _c) = world(GameMode::Survival);
    for rows in 1..=6u8 {
        let id = api(&mut g).create_container(rows, "t").expect("created");
        assert_eq!(contents(&mut g, id), vec![None; usize::from(rows) * 9]);
    }
    assert_eq!(api(&mut g).create_container(0, "t"), None);
    assert_eq!(api(&mut g).create_container(7, "t"), None);
    assert_eq!(api(&mut g).create_container(255, "t"), None);
    assert_eq!(g.container_count(), (6, 0));
}

#[test]
fn container_ids_are_never_reused() {
    let (mut g, _c) = world(GameMode::Survival);
    let a = api(&mut g).create_container(1, "a").unwrap();
    assert!(api(&mut g).remove_container(a));
    let b = api(&mut g).create_container(1, "b").unwrap();
    assert_ne!(a, b);
    assert_eq!(api(&mut g).container_items(a), None);
    assert!(!api(&mut g).remove_container(a), "already gone");
    assert!(!api(&mut g).set_container_slot(a, 0, stone(1)));
    // Block containers draw from the same counter.
    put(&mut g, CH, "minecraft:chest");
    let chest = container_at(&mut g, CH);
    assert_ne!(chest, a);
    assert_ne!(chest, b);
}

#[test]
fn set_container_slot_validates_the_slot_and_the_stack() {
    let (mut g, _c) = world(GameMode::Survival);
    let id = api(&mut g).create_container(2, "t").unwrap();
    assert!(api(&mut g).set_container_slot(id, 17, stone(64)));
    assert!(
        !api(&mut g).set_container_slot(id, 18, stone(1)),
        "out of range"
    );
    assert!(!api(&mut g).set_container_slot(id, 255, stone(1)));
    assert!(
        !api(&mut g).set_container_slot(id, 0, stone(65)),
        "too many"
    );
    let zero = Some(ItemStack::new(item_id("minecraft:stone"), 0));
    assert!(!api(&mut g).set_container_slot(id, 0, zero));
    let unknown = Some(ItemStack::new(u32::MAX, 1));
    assert!(!api(&mut g).set_container_slot(id, 0, unknown));
    assert!(!api(&mut g).set_container_slot(ContainerId(12345), 0, stone(1)));
    let items = contents(&mut g, id);
    assert_eq!(items[17], stone(64));
    assert_eq!(items.iter().flatten().count(), 1);
    // Clearing works.
    assert!(api(&mut g).set_container_slot(id, 17, None));
    assert_eq!(contents(&mut g, id), vec![None; 18]);
}

#[test]
fn window_container_viewers_slots_and_set_slot() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let id = api(&mut g).create_container(3, "Shop").unwrap();
    assert!(api(&mut g).container_viewers(id).is_empty());
    assert_eq!(api(&mut g).open_container_of(a.uuid), None);
    fill(&mut g, id, 4, stone(2));
    assert!(api(&mut g).open_container(a.uuid, id));
    assert!(api(&mut g).open_container(b.uuid, id));
    let ups = a.drain();
    let opens = opened(&ups);
    assert_eq!(opens.len(), 1);
    assert_eq!(opens[0].0, GENERIC3);
    assert_eq!(opens[0].1, "Shop");
    assert_eq!(opens[0].2, None);
    assert_eq!(opens[0].3[4], stone(2));
    // No lid for a window-only container.
    assert!(lids(&ups).is_empty());
    b.drain();
    let mut viewers = api(&mut g).container_viewers(id);
    viewers.sort();
    let mut want = vec![a.uuid, b.uuid];
    want.sort();
    assert_eq!(viewers, want);
    assert_eq!(api(&mut g).open_container_of(a.uuid), Some(id));
    // slot / set_slot read and write the open container.
    assert_eq!(api(&mut g).slot(a.uuid, Slot::Container(4)), Some(stone(2)));
    assert_eq!(api(&mut g).slot(a.uuid, Slot::Container(26)), Some(None));
    assert_eq!(api(&mut g).slot(a.uuid, Slot::Container(27)), None);
    assert!(api(&mut g).set_slot(a.uuid, Slot::Container(5), st("minecraft:apple", 9)));
    assert!(!api(&mut g).set_slot(a.uuid, Slot::Container(27), stone(1)));
    assert!(!api(&mut g).set_slot(a.uuid, Slot::Container(0), stone(0)));
    assert_eq!(contents(&mut g, id)[5], st("minecraft:apple", 9));
    // Both viewers see it.
    let want = (Slot::Container(5), st("minecraft:apple", 9));
    assert!(set_slots(&a.drain()).contains(&want));
    assert!(set_slots(&b.drain()).contains(&want));
    // After closing, the container slot is gone for slot / set_slot.
    assert!(api(&mut g).close_container(b.uuid));
    assert_eq!(api(&mut g).slot(b.uuid, Slot::Container(4)), None);
    assert!(!api(&mut g).set_slot(b.uuid, Slot::Container(4), stone(1)));
    assert_eq!(api(&mut g).container_viewers(id), vec![a.uuid]);
}

#[test]
fn removing_a_container_closes_its_viewers_and_returns_their_cursor() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, _| {});
    let id = api(&mut g).create_container(1, "t").unwrap();
    fill(&mut g, id, 0, stone(5));
    assert!(api(&mut g).open_container(c.uuid, id));
    mv(&c, Slot::Container(0), Slot::Cursor, 5);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), stone(5));
    c.drain();
    assert!(api(&mut g).remove_container(id));
    assert_eq!(close_updates(&c.drain()), 1);
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(slot_of(&g, &c, Slot::Cursor), None);
    assert_eq!(held_total(&g, &c, "minecraft:stone"), 5);
    assert_eq!(api(&mut g).container_items(id), None);
    assert_eq!(g.container_count(), (0, 0));
    assert_eq!(count(&log, "container_close"), 1, "the viewer's event");
}

#[test]
fn a_block_container_cannot_be_removed() {
    let (mut g, c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    assert!(api(&mut g).open_container(c.uuid, id));
    assert!(!api(&mut g).remove_container(id));
    assert_eq!(contents(&mut g, id)[0], stone(5));
    assert_eq!(api(&mut g).open_container_of(c.uuid), Some(id));
    assert_eq!(
        g.block_at(CH).and_then(blocks::name),
        Some("minecraft:chest")
    );
}

#[test]
fn block_container_is_only_for_container_blocks_inside_the_world() {
    let (mut g, _c) = world(GameMode::Survival);
    assert_eq!(api(&mut g).block_container(CH), None, "air");
    assert_eq!(api(&mut g).block_container(GROUND), None, "grass");
    assert_eq!(
        api(&mut g).block_container(BlockPos::new(3, 10_000, 0)),
        None
    );
    assert_eq!(
        api(&mut g).block_container(BlockPos::new(3, -10_000, 0)),
        None
    );
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    assert_eq!(container_at(&mut g, CH), id);
    // A container block in an unloaded chunk: the chunk is loaded for it.
    let far = BlockPos::new(1000, -60, 1000);
    assert!(api(&mut g).set_block(far, state("minecraft:barrel")));
    assert!(api(&mut g).block_container(far).is_some());
}

// ---- 7. crafting table ----

const RING: [u8; 8] = [0, 1, 2, 3, 5, 6, 7, 8];

#[test]
fn using_a_crafting_table_opens_the_window() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    let ups = c.drain();
    let opens = opened(&ups);
    assert_eq!(
        opens,
        vec![(
            ContainerKind::CraftingTable,
            "Crafting".to_string(),
            Some(CH),
            vec![]
        )]
    );
    assert_eq!(
        window_of(&g, &c),
        Some(Window::CraftingTable { pos: Some(CH) })
    );
    assert!(lids(&ups).is_empty());
    assert_eq!(
        api(&mut g).open_container_of(c.uuid),
        None,
        "not a generic window"
    );
    // Craft(0..9) exist now.
    for i in 0..9 {
        assert_eq!(api(&mut g).slot(c.uuid, Slot::Craft(i)), Some(None), "{i}");
    }
}

#[test]
fn a_cancelled_crafting_table_open_opens_nothing() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, e| {
        if let Event::ContainerOpen {
            kind, cancelled, ..
        } = e
        {
            assert_eq!(*kind, ContainerKind::CraftingTable);
            *cancelled = true;
        }
    });
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    assert!(opened(&c.drain()).is_empty());
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(count(&log, "container_open"), 1);
}

#[test]
fn a_recipe_that_needs_the_3x3_grid_crafts_at_the_table() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:crafting_table");
    give(&mut g, &c, inv(9), st("minecraft:oak_planks", 8));
    click(&mut g, &c);
    c.drain();
    for i in RING {
        mv(&c, inv(9), Slot::Craft(i), 1);
    }
    step(&mut g);
    for i in RING {
        assert_eq!(
            slot_of(&g, &c, Slot::Craft(i)),
            st("minecraft:oak_planks", 1),
            "{i}"
        );
    }
    assert_eq!(slot_of(&g, &c, inv(9)), None);
    assert_eq!(slot_of(&g, &c, Slot::CraftResult), st("minecraft:chest", 1));
    // The client was told.
    let sent = set_slots(&c.drain());
    assert!(
        sent.contains(&(Slot::CraftResult, st("minecraft:chest", 1))),
        "{sent:?}"
    );
    c.send(ClientAction::Craft { times: 1, to: None });
    step(&mut g);
    assert_eq!(held_total(&g, &c, "minecraft:chest"), 1);
    assert_eq!(held_total(&g, &c, "minecraft:oak_planks"), 0);
    assert_eq!(slot_of(&g, &c, Slot::CraftResult), None);
    for i in 0..9 {
        assert_eq!(slot_of(&g, &c, Slot::Craft(i)), None, "{i}");
    }
}

#[test]
fn craft_4_does_not_exist_without_a_table() {
    let (mut g, mut c) = world(GameMode::Survival);
    give(&mut g, &c, inv(9), st("minecraft:oak_planks", 8));
    assert!(player(&g, &c).slot_content(Slot::Craft(4)).is_none());
    assert_eq!(api(&mut g).slot(c.uuid, Slot::Craft(4)), None);
    assert!(!api(&mut g).set_slot(c.uuid, Slot::Craft(4), st("minecraft:oak_planks", 1)));
    c.drain();
    for i in [4u8, 5, 8] {
        mv(&c, inv(9), Slot::Craft(i), 1);
        c.send(ClientAction::SwapItems {
            a: inv(9),
            b: Slot::Craft(i),
        });
    }
    step(&mut g);
    assert_eq!(slot_of(&g, &c, inv(9)), st("minecraft:oak_planks", 8));
    assert_eq!(held_total(&g, &c, "minecraft:oak_planks"), 8);
    assert_eq!(slot_of(&g, &c, Slot::CraftResult), None);
    // The 2x2 grid itself works.
    mv(&c, inv(9), Slot::Craft(0), 1);
    step(&mut g);
    assert_eq!(
        slot_of(&g, &c, Slot::Craft(0)),
        st("minecraft:oak_planks", 1)
    );
}

#[test]
fn closing_the_table_returns_all_nine_grid_stacks() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    for i in 0..9u8 {
        assert!(api(&mut g).set_slot(c.uuid, Slot::Craft(i), st("minecraft:stick", 1 + i)));
    }
    c.drain();
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    assert_eq!(held_total(&g, &c, "minecraft:stick"), 45);
    assert_eq!(window_of(&g, &c), None);
    assert!(player(&g, &c).craft.iter().all(Option::is_none));
    assert!(g.items.is_empty(), "everything fit in the inventory");
}

#[test]
fn a_full_inventory_throws_the_grid_stacks_when_the_table_closes() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    for i in 0..36u8 {
        give(&mut g, &c, inv(i), st("minecraft:dirt", 64));
    }
    assert!(api(&mut g).set_slot(c.uuid, Slot::Craft(8), st("minecraft:stick", 3)));
    c.drain();
    c.send(ClientAction::CloseContainer);
    step(&mut g);
    assert_eq!(held_total(&g, &c, "minecraft:stick"), 0);
    assert_eq!(lying_total(&g, "minecraft:stick"), 3);
}

#[test]
fn breaking_the_table_closes_the_window_and_returns_the_grid() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    assert!(api(&mut g).set_slot(c.uuid, Slot::Craft(8), st("minecraft:stick", 3)));
    assert!(api(&mut g).set_slot(c.uuid, Slot::Craft(0), st("minecraft:coal", 2)));
    c.drain();
    assert!(g.set_block(CH, BlockState::AIR));
    step(&mut g);
    assert_eq!(close_updates(&c.drain()), 1);
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(held_total(&g, &c, "minecraft:stick"), 3);
    assert_eq!(held_total(&g, &c, "minecraft:coal"), 2);
}

#[test]
fn walking_away_from_the_table_closes_it_and_returns_the_grid() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, _| {});
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    assert!(api(&mut g).set_slot(c.uuid, Slot::Craft(7), st("minecraft:stick", 3)));
    c.drain();
    around_container(&c, 0.5, 8.5);
    c.mv(10.5);
    step(&mut g);
    assert!(window_of(&g, &c).is_some());
    c.mv(13.5);
    step(&mut g);
    assert_eq!(close_updates(&c.drain()), 1);
    assert_eq!(window_of(&g, &c), None);
    assert_eq!(held_total(&g, &c, "minecraft:stick"), 3);
    assert_eq!(count(&log, "container_close"), 1);
}

#[test]
fn an_api_crafting_table_has_no_position_and_ignores_distance() {
    let (mut g, mut c, log) = scripted_world(GameMode::Survival, |_, _| {});
    assert!(api(&mut g).open_crafting_table(c.uuid));
    assert!(!api(&mut g).open_crafting_table(Uuid::from_u128(0xdead)));
    let opens = opened(&c.drain());
    assert_eq!(
        opens,
        vec![(
            ContainerKind::CraftingTable,
            "Crafting".to_string(),
            None,
            vec![]
        )]
    );
    assert_eq!(window_of(&g, &c), Some(Window::CraftingTable { pos: None }));
    assert_eq!(count(&log, "container_open"), 0, "no event for the API");
    c.walk_to(0.5, 80.5);
    step(&mut g);
    step(&mut g);
    assert_eq!(window_of(&g, &c), Some(Window::CraftingTable { pos: None }));
    assert_eq!(close_updates(&c.drain()), 0);
    assert!(api(&mut g).set_slot(c.uuid, Slot::Craft(8), st("minecraft:stick", 2)));
    assert!(api(&mut g).close_container(c.uuid));
    assert_eq!(held_total(&g, &c, "minecraft:stick"), 2);
    assert_eq!(count(&log, "container_close"), 1);
}

#[test]
fn a_furnace_recipe_needs_the_table_and_the_result_follows_the_grid() {
    let (mut g, mut c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:crafting_table");
    click(&mut g, &c);
    for i in RING {
        assert!(api(&mut g).set_slot(c.uuid, Slot::Craft(i), st("minecraft:cobblestone", 1)));
    }
    step(&mut g);
    assert_eq!(
        slot_of(&g, &c, Slot::CraftResult),
        st("minecraft:furnace", 1)
    );
    // Removing one ingredient takes the result away.
    c.drain();
    mv(&c, Slot::Craft(8), inv(20), 1);
    step(&mut g);
    assert_eq!(slot_of(&g, &c, Slot::CraftResult), None);
    assert!(set_slots(&c.drain()).contains(&(Slot::CraftResult, None)));
}

// ---- 8. persistence ----

#[test]
fn container_content_changes_mark_the_chunk_dirty() {
    let storage = MemStorage::default();
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let mut c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    fill(&mut g, id, 0, stone(5));
    click(&mut g, &c);
    c.drain();
    api(&mut g).save_all();
    step(&mut g);
    assert!(!g.chunks.is_dirty(ORIGIN), "saved");
    // An inventory action.
    mv(&c, Slot::Container(0), inv(9), 2);
    step(&mut g);
    assert!(g.chunks.is_dirty(ORIGIN), "moved out of the chest");
    api(&mut g).save_all();
    step(&mut g);
    assert!(!g.chunks.is_dirty(ORIGIN));
    // A move into the chest and a drop count the same.
    mv(&c, inv(9), Slot::Container(0), 2);
    step(&mut g);
    assert!(g.chunks.is_dirty(ORIGIN), "moved into the chest");
    api(&mut g).save_all();
    step(&mut g);
    assert!(!g.chunks.is_dirty(ORIGIN));
    c.send(ClientAction::DropItems {
        from: Slot::Container(0),
        count: 1,
    });
    step(&mut g);
    assert!(g.chunks.is_dirty(ORIGIN), "dropped from the chest");
    api(&mut g).save_all();
    step(&mut g);
    assert!(!g.chunks.is_dirty(ORIGIN));
    // The API.
    assert!(api(&mut g).set_container_slot(id, 3, st("minecraft:apple", 1)));
    assert!(g.chunks.is_dirty(ORIGIN), "set_container_slot");
    api(&mut g).save_all();
    step(&mut g);
    assert!(!g.chunks.is_dirty(ORIGIN));
    // A rejected action does not.
    mv(&c, Slot::Container(9), inv(9), 2);
    step(&mut g);
    assert!(!g.chunks.is_dirty(ORIGIN), "nothing changed");
    // The saved chunk holds the contents.
    api(&mut g).save_all();
    let saved = storage.inner.lock().unwrap().chunks.get(&(0, 0)).cloned();
    let saved = saved.expect("saved");
    let Some(composter_world::BlockEntity::Container { items, .. }) = saved.block_entity(CH) else {
        panic!("a container entity was stored");
    };
    assert_eq!(items[3], st("minecraft:apple", 1));
}

#[test]
fn a_creative_player_sets_slots_of_the_open_container_directly() {
    let (mut g, c) = world(GameMode::Creative);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    click(&mut g, &c);
    c.send(ClientAction::CreativeSetSlot {
        slot: Slot::Container(4),
        item: stone(64),
    });
    step(&mut g);
    assert_eq!(contents(&mut g, id)[4], stone(64));
    // A survival player cannot.
    let (mut g, c) = world(GameMode::Survival);
    put(&mut g, CH, "minecraft:chest");
    let id = container_at(&mut g, CH);
    click(&mut g, &c);
    c.send(ClientAction::CreativeSetSlot {
        slot: Slot::Container(4),
        item: stone(64),
    });
    step(&mut g);
    assert_eq!(contents(&mut g, id)[4], None);
}

#[test]
fn a_creative_set_into_a_station_obeys_the_slot_rules() {
    let (mut g, c) = world(GameMode::Creative);
    put(&mut g, CH, "minecraft:enchanting_table");
    click(&mut g, &c);
    // The enchanting item slot takes one, the result of other stations nothing.
    c.send(ClientAction::CreativeSetSlot {
        slot: Slot::Container(0),
        item: st("minecraft:diamond_sword", 1),
    });
    c.send(ClientAction::CreativeSetSlot {
        slot: Slot::Container(1),
        item: st("minecraft:stone", 1),
    });
    step(&mut g);
    assert_eq!(
        api(&mut g).slot(c.uuid, Slot::Container(0)),
        Some(st("minecraft:diamond_sword", 1))
    );
    assert_eq!(api(&mut g).slot(c.uuid, Slot::Container(1)), Some(None));
}

fn double_chest(g: &mut Game) {
    // Facing north, the `left` half is at x and the `right` half at x + 1.
    for (pos, kind) in [(CH, "left"), (BlockPos::new(CH.x + 1, CH.y, CH.z), "right")] {
        let state = blocks::state_from_properties(
            "minecraft:chest",
            &[("facing", "north"), ("type", kind), ("waterlogged", "false")],
        )
        .unwrap();
        assert!(g.set_block(pos, state));
    }
}

#[test]
fn a_double_chest_opens_as_one_54_slot_window_right_half_first() {
    let (mut g, mut c) = world(GameMode::Survival);
    double_chest(&mut g);
    let right = BlockPos::new(CH.x + 1, CH.y, CH.z);
    let (l, r) = (container_at(&mut g, CH), container_at(&mut g, right));
    fill(&mut g, l, 0, st("minecraft:dirt", 7));
    fill(&mut g, r, 0, stone(5));
    click(&mut g, &c);
    let open = opened(&c.drain());
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].3.len(), 54);
    assert_eq!(open[0].0, ContainerKind::Generic { rows: 6 });
    assert_eq!(open[0].3[0], stone(5));
    assert_eq!(open[0].3[27], st("minecraft:dirt", 7));
    // A move into the second half lands in the left chest.
    give(&mut g, &c, inv(0), stone(3));
    mv(&c, inv(0), Slot::Container(30), 3);
    step(&mut g);
    assert_eq!(contents(&mut g, l)[3], stone(3));
    // A hopper-style write to a half shows in the window.
    fill(&mut g, r, 1, stone(9));
    step(&mut g);
    assert_eq!(api(&mut g).slot(c.uuid, Slot::Container(1)), Some(stone(9)));
}

#[test]
fn plugin_double_inventory_survives_close_but_not_removal() {
    let (mut g, c) = world(GameMode::Survival);
    double_chest(&mut g);
    let right = BlockPos::new(CH.x + 1, CH.y, CH.z);
    let result = g.api_double_chest(CH).unwrap();
    assert_eq!(g.api_double_chest(right).unwrap(), result);
    let id = crate::extension::ContainerId(result[0].parse().unwrap());
    assert!(api(&mut g).open_container(c.uuid, id));
    assert!(api(&mut g).close_container(c.uuid));
    assert!(api(&mut g).set_container_slot(id, 27, stone(4)));
    let left_id = container_at(&mut g, CH);
    assert_eq!(contents(&mut g, left_id)[0], stone(4));
    assert!(g.set_block(right, blocks::default_state("minecraft:air").unwrap()));
    assert!(api(&mut g).container_items(id).is_none());
    assert!(g.api_double_chest(CH).is_none());
}

#[test]
fn a_key_on_the_other_half_blocks_opening_until_the_held_name_matches() {
    use composter_nbt::{Compound, Tag};
    let (mut g, mut c) = world(GameMode::Survival);
    double_chest(&mut g);
    let right = BlockPos::new(CH.x + 1, CH.y, CH.z);
    let components = Compound::new().with("minecraft:custom_name", "Keeper");
    let predicate = Compound::new().with("components", Tag::Compound(components));
    let data = composter_world::ContainerMetadata::capture(&Compound::new().with("lock", Tag::Compound(predicate)));
    g.apply_container_snapshot(right, vec![None; 27], None, data).unwrap();
    give(&mut g, &c, inv(0), st("minecraft:stick", 1));
    click(&mut g, &c);
    assert!(opened(&c.drain()).is_empty());
    let mut key = stack("minecraft:stick", 1);
    key.meta = Some(Arc::new(ItemMeta {
        custom_name: Some("Keeper".into()),
        ..ItemMeta::default()
    }));
    give(&mut g, &c, inv(0), Some(key));
    click(&mut g, &c);
    assert_eq!(opened(&c.drain()).len(), 1);
}

#[test]
fn plugin_hopper_and_dispenser_windows_open_with_their_own_shape() {
    for (shape, slots, kind) in [
        ("hopper", 5usize, ContainerKind::Hopper),
        ("dispenser", 9, ContainerKind::Dispenser),
        ("dropper", 9, ContainerKind::Dropper),
    ] {
        let (mut g, mut c) = world(GameMode::Survival);
        let id: u64 = api(&mut g).ext_op("container_create", &[shape.into(), "Mine".into()]).expect("created")[0].parse().unwrap();
        let id = crate::extension::ContainerId(id);
        assert_eq!(api(&mut g).container_items(id).expect("exists").len(), slots, "{shape}");
        fill(&mut g, id, 1, st("minecraft:apple", 3));
        c.drain();
        assert!(api(&mut g).open_container(c.uuid, id));
        let opened = c.drain().into_iter().find_map(|u| match u {
            ViewUpdate::OpenContainer { kind, title, items, .. } => Some((kind, title, items)),
            _ => None,
        });
        let (got, title, items) = opened.expect("a window was opened");
        assert_eq!((got, title.as_str(), items.len()), (kind, "Mine", slots), "{shape}");
        assert_eq!(items[1], st("minecraft:apple", 3));
        // A client click on its last slot lands in the plugin container.
        give(&mut g, &c, inv(0), stone(5));
        mv(&c, inv(0), Slot::Container((slots - 1) as u8), 5);
        step(&mut g);
        assert_eq!(contents(&mut g, id)[slots - 1], stone(5), "{shape}");
        assert!(api(&mut g).ext_op("container_create", &["furnace".into(), "x".into()]).is_none());
    }
}

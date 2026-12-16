//! Block behaviour through `composter-blocks`: orientation, double blocks, obstruction by the real
//! boxes of players, the `BlockPlace` event, cascades when the support goes, doors and levers
//! toggled by hand, breaking doors, interactive blocks without implemented interaction and
//! adventure mode.
//!
//! Flat world: the grass layer is y = -61, a player stands at (0.5, -60, 0.5) looking south.
//! `GROUND` is the block clicked to build on top of it and `ABOVE` the block that gets placed.

use composter_data::blocks;
use composter_world::Rotation;

use super::*;

const GROUND: BlockPos = BlockPos::new(3, -61, 0);
const ABOVE: BlockPos = BlockPos::new(3, -60, 0);
const UP2: BlockPos = BlockPos::new(3, -59, 0);

mod block_events;
mod piston;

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

/// Alice and a second viewer bob.
fn pair(mode: GameMode) -> (Game, Client, Client) {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, mode);
    a.drain();
    b.drain();
    (g, a, b)
}

fn put(g: &mut Game, pos: BlockPos, block: BlockState) {
    assert!(g.set_block(pos, block), "{pos:?} changes");
}

fn use_at(c: &Client, hand: Hand, pos: BlockPos, face: Face, cursor: [f32; 3]) {
    c.send(ClientAction::UseItemOn {
        hand,
        pos,
        face,
        cursor,
    });
}

fn use_on(c: &Client, pos: BlockPos, face: Face) {
    use_at(c, Hand::Main, pos, face, [0.5, 0.5, 0.5]);
}

fn hold(g: &mut Game, c: &Client, name: &str) {
    give(g, c, Slot::Inventory(0), some_stack(name, 8));
}

fn has(s: BlockState, key: &str, value: &str) -> bool {
    blocks::properties(s).any(|p| p == (key, value))
}

/// `s` with some properties replaced.
fn with(s: BlockState, changes: &[(&str, &str)]) -> BlockState {
    let mut props: Vec<(&str, &str)> = blocks::properties(s).collect();
    for (k, v) in changes {
        match props.iter_mut().find(|p| p.0 == *k) {
            Some(p) => p.1 = v,
            None => props.push((k, v)),
        }
    }
    blocks::state_from_properties(blocks::name(s).unwrap(), &props).unwrap()
}

fn name_of(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).unwrap()).unwrap()
}

fn is_air(g: &Game, pos: BlockPos) -> bool {
    g.block_at(pos) == Some(BlockState::AIR)
}

/// A closed door of the given kind, both halves, facing south.
fn put_door(g: &mut Game, pos: BlockPos, door: &str) {
    let lower = with(
        state(door),
        &[("half", "lower"), ("facing", "south"), ("open", "false")],
    );
    put(g, pos, lower);
    put(
        g,
        BlockPos::new(pos.x, pos.y + 1, pos.z),
        with(lower, &[("half", "upper")]),
    );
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

fn effects(updates: &[ViewUpdate]) -> Vec<BlockPos> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::BlockBreakEffect { pos, .. } => Some(*pos),
            _ => None,
        })
        .collect()
}

fn looking(g: &mut Game, c: &Client, yaw: f32) {
    player_mut(g, c).rotation = Rotation { yaw, pitch: 0.0 };
}

fn dropped_of(g: &Game, name: &str) -> u32 {
    let id = item_id(name);
    g.items
        .values()
        .filter(|i| i.stack.item == id)
        .map(|i| u32::from(i.stack.count))
        .sum()
}

fn at(g: &mut Game, c: &Client, x: f64, y: f64, z: f64) {
    player_mut(g, c).position = Position { x, y, z };
}

/// A click that must be refused: the clicked and face blocks and both hands are resynced and
/// the world does not change.
fn expect_rejected(g: &mut Game, c: &mut Client, pos: BlockPos, face: Face) {
    let target = face.offset(pos);
    let before = (g.block_at(pos), g.block_at(target));
    c.drain();
    use_on(c, pos, face);
    step(g);
    let updates = c.drain();
    let expected: Vec<_> = [(pos, before.0), (target, before.1)]
        .into_iter()
        .filter_map(|(p, s)| s.map(|s| (p, s)))
        .collect();
    assert_eq!(block_changes(&updates), expected, "{pos:?} {face:?}");
    let slots = set_slots(&updates);
    let held = player(g, c).held;
    for slot in [held, crate::session::OFFHAND_SLOT] {
        assert!(
            slots.iter().any(|(s, _)| *s == Slot::Inventory(slot)),
            "slot {slot} is resent: {slots:?}"
        );
    }
    assert_eq!((g.block_at(pos), g.block_at(target)), before);
}

/// Mines with the bare hand, finishing as early as allowed (instant blocks break on the start).
fn mine(g: &mut Game, c: &Client, pos: BlockPos) {
    let block = g.block_at(pos).expect("loaded");
    let held = player(g, c).inventory[0].as_ref().map(|s| s.item);
    let rate = composter_data::mining::break_progress_per_tick(
        block,
        held,
        &composter_data::mining::MiningContext::default(),
    );
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
    step(g);
    if rate >= 1.0 {
        return;
    }
    let mut ticks = 1;
    while rate * (ticks as f32) < 0.7 {
        ticks += 1;
        assert!(ticks < 10_000, "the block can be mined");
    }
    for _ in 1..ticks {
        step(g);
    }
    c.send(ClientAction::DigFinish {
        pos,
        face: Face::Up,
    });
    step(g);
}

/// Hooks for `BlockPlace` and `PlayerInteract`.
#[derive(Default)]
struct Hooks {
    seen: Vec<(BlockPos, BlockState, BlockState)>,
    set_state: Option<BlockState>,
    cancel_place: bool,
    cancel_interact: bool,
}

fn hooked(mode: GameMode) -> (Game, Client, Client, Arc<Mutex<Hooks>>) {
    let hooks = Arc::new(Mutex::new(Hooks::default()));
    let shared = Arc::clone(&hooks);
    let (mut g, _log) = scripted(move |_, event| {
        let mut h = shared.lock().unwrap();
        match event {
            Event::BlockPlace {
                pos,
                state,
                replaced,
                cancelled,
                ..
            } => {
                h.seen.push((*pos, *state, *replaced));
                if let Some(s) = h.set_state {
                    *state = s;
                }
                *cancelled = h.cancel_place;
            }
            Event::PlayerInteract { cancelled, .. } => {
                *cancelled = h.cancel_interact;
            }
            _ => {}
        }
    });
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, mode);
    a.drain();
    b.drain();
    (g, a, b, hooks)
}

// ---- 1. orientation ----

#[test]
fn stairs_and_furnaces_face_from_the_players_yaw() {
    let (mut g, a) = world(GameMode::Creative);
    // yaw 0 south, 90 west, 180 north, 270 east: stairs face the player's direction, the
    // furnace its opposite.
    for (n, (yaw, stairs, furnace)) in [
        (0.0, "south", "north"),
        (90.0, "west", "east"),
        (180.0, "north", "south"),
        (270.0, "east", "west"),
    ]
    .into_iter()
    .enumerate()
    {
        looking(&mut g, &a, yaw);
        let z = n as i32;
        hold(&mut g, &a, "minecraft:oak_stairs");
        use_on(&a, BlockPos::new(3, -61, z), Face::Up);
        step(&mut g);
        hold(&mut g, &a, "minecraft:furnace");
        use_on(&a, BlockPos::new(5, -61, z), Face::Up);
        step(&mut g);
        let s = g.block_at(BlockPos::new(3, -60, z)).unwrap();
        assert!(
            has(s, "facing", stairs) && has(s, "half", "bottom"),
            "{yaw}"
        );
        let f = g.block_at(BlockPos::new(5, -60, z)).unwrap();
        assert_eq!(blocks::name(f), Some("minecraft:furnace"));
        assert!(has(f, "facing", furnace), "{yaw}");
    }
}

#[test]
fn slabs_take_the_half_from_the_click_and_merge_into_double_slabs() {
    let (mut g, a) = world(GameMode::Creative);
    put(&mut g, ABOVE, stone());
    hold(&mut g, &a, "minecraft:stone_slab");
    // The upper half of a side face: a top slab beside the stone.
    use_at(&a, Hand::Main, ABOVE, Face::East, [1.0, 0.8, 0.5]);
    // The lower half: a bottom slab.
    use_at(&a, Hand::Main, ABOVE, Face::West, [0.0, 0.2, 0.5]);
    step(&mut g);
    let top = g.block_at(BlockPos::new(4, -60, 0)).unwrap();
    assert_eq!(blocks::name(top), Some("minecraft:stone_slab"));
    assert!(has(top, "type", "top"));
    let bottom = g.block_at(BlockPos::new(2, -60, 0)).unwrap();
    assert!(has(bottom, "type", "bottom"));
    // A second slab on the upper face of a bottom slab merges.
    use_at(
        &a,
        Hand::Main,
        BlockPos::new(2, -60, 0),
        Face::Up,
        [0.5, 1.0, 0.5],
    );
    step(&mut g);
    let double = g.block_at(BlockPos::new(2, -60, 0)).unwrap();
    assert!(has(double, "type", "double"), "{double:?}");
    assert!(is_air(&g, BlockPos::new(2, -59, 0)));
    // A double slab is not replaced by another slab: the next one goes on top of it.
    use_at(
        &a,
        Hand::Main,
        BlockPos::new(2, -60, 0),
        Face::Up,
        [0.5, 1.0, 0.5],
    );
    step(&mut g);
    assert!(has(
        g.block_at(BlockPos::new(2, -60, 0)).unwrap(),
        "type",
        "double"
    ));
    assert!(has(
        g.block_at(BlockPos::new(2, -59, 0)).unwrap(),
        "type",
        "bottom"
    ));
}

// ---- 2. double blocks ----

#[test]
fn a_door_places_both_halves_and_tells_every_viewer() {
    let (mut g, mut a, mut b) = pair(GameMode::Creative);
    hold(&mut g, &a, "minecraft:oak_door");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    let lower = g.block_at(ABOVE).unwrap();
    let upper = g.block_at(UP2).unwrap();
    assert_eq!(blocks::name(lower), Some("minecraft:oak_door"));
    assert!(has(lower, "half", "lower") && has(lower, "facing", "south"));
    assert_eq!(upper, with(lower, &[("half", "upper")]));
    for c in [&mut a, &mut b] {
        let changes = block_changes(&c.drain());
        assert!(changes.contains(&(ABOVE, lower)), "{changes:?}");
        assert!(changes.contains(&(UP2, upper)), "{changes:?}");
    }
}

#[test]
fn a_bed_places_foot_and_head() {
    let (mut g, mut a, mut b) = pair(GameMode::Creative);
    hold(&mut g, &a, "minecraft:red_bed");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    let head_pos = BlockPos::new(3, -60, 1);
    let foot = g.block_at(ABOVE).unwrap();
    let head = g.block_at(head_pos).unwrap();
    assert!(has(foot, "part", "foot") && has(foot, "facing", "south"));
    assert!(has(head, "part", "head") && has(head, "facing", "south"));
    for c in [&mut a, &mut b] {
        let changes = block_changes(&c.drain());
        assert!(changes.contains(&(ABOVE, foot)) && changes.contains(&(head_pos, head)));
    }
    // The head position occupied by stone: refused.
    put(&mut g, BlockPos::new(3, -60, 4), stone());
    expect_rejected(&mut g, &mut a, BlockPos::new(3, -61, 3), Face::Up);
    assert!(is_air(&g, BlockPos::new(3, -60, 3)));
}

#[test]
fn a_door_is_refused_when_the_upper_position_is_occupied() {
    let (mut g, mut a) = {
        let (g, a) = world(GameMode::Survival);
        (g, a)
    };
    put(&mut g, UP2, stone());
    hold(&mut g, &a, "minecraft:oak_door");
    expect_rejected(&mut g, &mut a, GROUND, Face::Up);
    assert!(is_air(&g, ABOVE));
    assert_eq!(
        player(&g, &a).inventory[0],
        some_stack("minecraft:oak_door", 8)
    );
}

#[test]
fn a_door_is_refused_when_its_upper_half_overlaps_another_player() {
    let (mut g, mut a, b) = pair(GameMode::Creative);
    // Bob floats with his feet at the upper half's level; the lower half is clear of him.
    at(&mut g, &b, 3.5, -59.0, 0.1);
    hold(&mut g, &a, "minecraft:oak_door");
    expect_rejected(&mut g, &mut a, GROUND, Face::Up);
    assert!(is_air(&g, ABOVE) && is_air(&g, UP2));
    // Away from the door panel (it lies on the z 0..3/16 side for a south-facing door).
    at(&mut g, &b, 3.5, -59.0, 0.9);
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(name_of(&g, ABOVE), "minecraft:oak_door");
    assert_eq!(name_of(&g, UP2), "minecraft:oak_door");
}

#[test]
fn a_door_overlapping_only_the_placers_own_body_is_refused() {
    let (mut g, mut a) = world(GameMode::Creative);
    // Alice stands where the south-facing panel (z 0..3/16 of the block) is.
    at(&mut g, &a, 3.5, -60.0, 0.1);
    hold(&mut g, &a, "minecraft:oak_door");
    expect_rejected(&mut g, &mut a, GROUND, Face::Up);
    assert!(is_air(&g, ABOVE) && is_air(&g, UP2));
    // Standing clear of the panel, the same placement works.
    at(&mut g, &a, 3.5, -60.0, 0.6);
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(name_of(&g, UP2), "minecraft:oak_door");
}

// ---- 3. obstruction ----

#[test]
fn obstruction_uses_the_real_boxes_and_spectators_do_not_obstruct() {
    let (mut g, mut a, b) = pair(GameMode::Creative);
    // Bob stands just above a carpet's top (1/16 high), inside the block column.
    at(&mut g, &b, 3.5, -59.9, 0.5);
    hold(&mut g, &a, "minecraft:white_carpet");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(name_of(&g, ABOVE), "minecraft:white_carpet");
    // A full block or a half slab there would reach into his feet.
    put(&mut g, ABOVE, BlockState::AIR);
    for item in ["minecraft:stone", "minecraft:stone_slab"] {
        hold(&mut g, &a, item);
        expect_rejected(&mut g, &mut a, GROUND, Face::Up);
        assert!(is_air(&g, ABOVE), "{item}");
    }
    // Bob in the middle of the block: even the carpet is refused.
    at(&mut g, &b, 3.5, -60.0, 0.5);
    hold(&mut g, &a, "minecraft:white_carpet");
    expect_rejected(&mut g, &mut a, GROUND, Face::Up);
    // A spectator does not obstruct.
    set_mode(&mut g, &b, GameMode::Spectator);
    hold(&mut g, &a, "minecraft:stone");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
}

// ---- 4. the BlockPlace event ----

#[test]
fn a_cancelled_block_place_places_nothing_and_resyncs_both_hands() {
    let (mut g, mut a, _b, hooks) = hooked(GameMode::Survival);
    hooks.lock().unwrap().cancel_place = true;
    hold(&mut g, &a, "minecraft:oak_door");
    expect_rejected(&mut g, &mut a, GROUND, Face::Up);
    assert!(is_air(&g, ABOVE) && is_air(&g, UP2));
    assert_eq!(
        player(&g, &a).inventory[0],
        some_stack("minecraft:oak_door", 8)
    );
    assert_eq!(hooks.lock().unwrap().seen.len(), 1);
}

#[test]
fn an_extension_may_change_a_door_to_another_state_of_the_same_door() {
    let (mut g, a, mut b, hooks) = hooked(GameMode::Creative);
    // The original placement.
    hold(&mut g, &a, "minecraft:oak_door");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    let original = hooks.lock().unwrap().seen[0].1;
    let original_upper = g.block_at(UP2).unwrap();
    assert!(has(original, "facing", "south"));
    for pos in [ABOVE, UP2] {
        put(&mut g, pos, BlockState::AIR);
    }
    b.drain();
    // Now another facing for the lower half.
    let other = with(original, &[("facing", "east")]);
    hooks.lock().unwrap().set_state = Some(other);
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(other));
    // The upper half stays a door; the neighbour update of the lower half (vanilla's door
    // `updateShape`) copies the lower half's properties onto it.
    let upper = g.block_at(UP2).unwrap();
    assert_eq!(upper, with(other, &[("half", "upper")]));
    assert_ne!(upper, original_upper);
    let changes = block_changes(&b.drain());
    assert!(changes.contains(&(ABOVE, other)) && changes.contains(&(UP2, upper)));
}

#[test]
fn an_extension_may_replace_a_door_by_stone_without_an_upper_half() {
    let (mut g, a, _b, hooks) = hooked(GameMode::Creative);
    hooks.lock().unwrap().set_state = Some(stone());
    hold(&mut g, &a, "minecraft:oak_door");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(ABOVE), Some(stone()));
    assert!(is_air(&g, UP2));
}

#[test]
fn an_invalid_state_from_the_extension_is_rejected() {
    let (mut g, mut a, _b, hooks) = hooked(GameMode::Creative);
    hooks.lock().unwrap().set_state = Some(BlockState(blocks::STATE_COUNT));
    hold(&mut g, &a, "minecraft:stone");
    expect_rejected(&mut g, &mut a, GROUND, Face::Up);
    assert!(is_air(&g, ABOVE));
}

#[test]
fn a_state_from_the_extension_that_collides_with_a_body_is_rejected() {
    let (mut g, mut a, b, hooks) = hooked(GameMode::Creative);
    at(&mut g, &b, 3.5, -60.0, 0.5);
    // A torch has no box: accepted as it is.
    hold(&mut g, &a, "minecraft:torch");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    assert_eq!(name_of(&g, ABOVE), "minecraft:torch");
    put(&mut g, ABOVE, BlockState::AIR);
    // The extension turns it into stone, which collides with bob.
    hooks.lock().unwrap().set_state = Some(stone());
    expect_rejected(&mut g, &mut a, GROUND, Face::Up);
    assert!(is_air(&g, ABOVE));
}

#[test]
fn walking_rejects_new_terrain_collisions_but_allows_leaving_a_block() {
    for mode in [GameMode::Survival, GameMode::Creative, GameMode::Spectator] {
        let (mut g, mut c) = world(mode);
        put(&mut g, ABOVE, stone());
        put(&mut g, UP2, stone());
        let start = player(&g, &c).position;
        c.drain();
        let inside = Position { x: 3.5, ..start };
        c.send(ClientAction::Move {
            position: Some(inside),
            rotation: None,
            on_ground: true,
        });
        step(&mut g);
        if mode == GameMode::Spectator {
            assert_eq!(player(&g, &c).position, inside);
        } else {
            assert_eq!(player(&g, &c).position, start);
            assert!(c.drain().iter().any(|u| {
                matches!(u, ViewUpdate::Teleport { position, .. } if *position == start)
            }));
        }
        // A block already overlapping the player must never trap them there.
        at(&mut g, &c, inside.x, inside.y, inside.z);
        c.send(ClientAction::Move {
            position: Some(start),
            rotation: None,
            on_ground: true,
        });
        step(&mut g);
        assert_eq!(player(&g, &c).position, start);
    }
}

#[test]
fn decoration_item_components_roundtrip_through_placement_and_real_mining() {
    use composter_nbt::{Compound, Tag};
    use crate::components;
    let layers = Tag::List(vec![Tag::Compound(Compound::new().with("pattern", "minecraft:creeper").with("color", "blue"))]);
    let profile = Tag::Compound(Compound::new().with("name", "Alex").with("id", Tag::IntArray(vec![1, 2, 3, 4])));
    for (name, key, field, value) in [
        ("minecraft:red_banner", "minecraft:banner_patterns", "patterns", layers),
        ("minecraft:player_head", "minecraft:profile", "profile", profile),
    ] {
        let (mut g, mut c) = world(GameMode::Survival);
        let mut stack = some_stack(name, 1).unwrap();
        components::set(&mut stack, key, Some(value.clone()));
        if field == "profile" {
            components::set(&mut stack, "minecraft:note_block_sound", Some(Tag::string("probe:custom")));
        }
        let mut meta = stack.meta.as_deref().cloned().unwrap();
        meta.custom_name = Some("Decorated".to_owned());
        stack.meta = Some(std::sync::Arc::new(meta));
        give(&mut g, &c, Slot::Inventory(0), Some(stack.clone()));
        c.drain();
        use_on(&c, GROUND, Face::Up);
        step(&mut g);
        assert_eq!(name_of(&g, ABOVE), name);
        assert!(slot_of(&g, &c, Slot::Inventory(0)).is_none());
        let tags = g.decoration_at(ABOVE).unwrap().fields();
        assert_eq!(tags.get(field), Some(&value));
        assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::BlockEntity { pos, .. } if *pos == ABOVE)));
        assert_eq!(g.api_block_drops(ABOVE, None), vec![stack.clone()], "non-destructive getDrops");
        mine(&mut g, &c, ABOVE);
        assert!(is_air(&g, ABOVE));
        assert_eq!(dropped_of(&g, name), 1, "{name} exactly once");
        assert!(g.items.values().any(|item| item.stack == stack), "recover {stack:?}");
        put(&mut g, ABOVE, state(name));
        assert_eq!(g.api_block_drops(ABOVE, None), vec![some_stack(name, 1).unwrap()], "no stale data");
    }
}

#[test]
fn decoration_items_survive_wall_and_support_changes_without_exposing_tile_pdc() {
    use composter_nbt::{Compound, Tag};
    use crate::components;
    let (mut g, c) = world(GameMode::Survival);
    let mut stack = some_stack("minecraft:lime_banner", 1).unwrap();
    let layers = Tag::List(vec![Tag::Compound(Compound::new().with("pattern", "minecraft:stripe_top").with("color", "red"))]);
    components::set(&mut stack, "minecraft:banner_patterns", Some(layers));
    give(&mut g, &c, Slot::Inventory(0), Some(stack.clone()));
    put(&mut g, ABOVE, stone());
    let at = Face::South.offset(ABOVE);
    use_on(&c, ABOVE, Face::South);
    step(&mut g);
    assert_eq!(name_of(&g, at), "minecraft:lime_wall_banner");
    let mut tags = g.decoration_at(at).unwrap().fields();
    tags.insert("PublicBukkitValues", Compound::new().with("private:key", "secret"));
    let data = composter_world::Decoration::capture("minecraft:banner", &tags).unwrap();
    *g.chunks.entity_mut(at).unwrap() = composter_world::BlockEntity::Decoration(data);
    assert_eq!(g.api_block_drops(at, None), vec![stack.clone()]);
    assert!(g.api_break_naturally(ABOVE, None, false));
    assert!(is_air(&g, at));
    assert_eq!(dropped_of(&g, "minecraft:lime_banner"), 1);
    assert!(g.items.values().any(|item| item.stack == stack));
}

#[test]
fn decoration_natural_break_copies_only_the_components_of_the_head_kind() {
    use composter_nbt::{Compound, Tag};
    use crate::components;
    for name in ["minecraft:player_head", "minecraft:zombie_head"] {
        let (mut g, _c) = world(GameMode::Survival);
        put(&mut g, ABOVE, state(name));
        let fields = Compound::new()
            .with("profile", Compound::new().with("name", "Alex"))
            .with("note_block_sound", "probe:custom")
            .with("custom_name", "Named")
            .with("PublicBukkitValues", Compound::new().with("probe:private", 55));
        let data = composter_world::Decoration::capture("minecraft:skull", &fields).unwrap();
        *g.chunks.entity_mut(ABOVE).unwrap() = composter_world::BlockEntity::Decoration(data);
        let expected = g.api_block_drops(ABOVE, None);
        assert!(g.api_break_naturally(ABOVE, None, true));
        assert_eq!(dropped_of(&g, name), 1);
        let stack = &g.items.values().next().unwrap().stack;
        assert_eq!(expected.as_slice(), std::slice::from_ref(stack));
        assert_eq!(stack.meta.as_deref().unwrap().custom_name.as_deref(), Some("Named"));
        let player = name == "minecraft:player_head";
        assert_eq!(components::get(stack, "minecraft:profile").is_some(), player);
        assert_eq!(components::get(stack, "minecraft:note_block_sound"), player.then(|| Tag::string("probe:custom")));
        assert!(components::get(stack, "minecraft:custom_data").is_none());
    }
}

#[test]
fn decoration_malformed_item_does_not_place_or_consume() {
    let (mut g, c) = world(GameMode::Survival);
    let mut stack = some_stack("minecraft:player_head", 1).unwrap();
    crate::components::set(&mut stack, "minecraft:note_block_sound", Some(composter_nbt::Tag::string("bad sound")));
    give(&mut g, &c, Slot::Inventory(0), Some(stack.clone()));
    use_on(&c, GROUND, Face::Up);
    step(&mut g);
    assert!(is_air(&g, ABOVE));
    assert_eq!(slot_of(&g, &c, Slot::Inventory(0)), Some(stack));
}

// ---- 5. cascades ----

fn torch_on_dirt(g: &mut Game) {
    put(g, ABOVE, state("minecraft:dirt"));
    put(g, UP2, state("minecraft:torch"));
}

#[test]
fn breaking_the_support_in_survival_pops_the_torch_which_drops() {
    let (mut g, mut a, mut b) = pair(GameMode::Survival);
    torch_on_dirt(&mut g);
    a.drain();
    b.drain();
    mine(&mut g, &a, ABOVE);
    assert!(is_air(&g, ABOVE) && is_air(&g, UP2));
    assert_eq!(dropped_of(&g, "minecraft:torch"), 1);
    assert_eq!(dropped_of(&g, "minecraft:dirt"), 1);
    let seen = effects(&b.drain());
    assert!(seen.contains(&ABOVE) && seen.contains(&UP2), "{seen:?}");
}

#[test]
fn breaking_the_support_in_creative_gives_no_drop_but_the_torch_drops() {
    let (mut g, a, mut b) = pair(GameMode::Creative);
    torch_on_dirt(&mut g);
    b.drain();
    mine(&mut g, &a, ABOVE);
    assert!(is_air(&g, ABOVE) && is_air(&g, UP2));
    assert_eq!(dropped_of(&g, "minecraft:dirt"), 0);
    assert_eq!(dropped_of(&g, "minecraft:torch"), 1);
    assert!(effects(&b.drain()).contains(&UP2));
}

#[test]
fn replacing_the_support_through_the_api_pops_what_stood_on_it() {
    let (mut g, mut a, mut b) = pair(GameMode::Survival);
    torch_on_dirt(&mut g);
    put(&mut g, BlockPos::new(3, -60, 3), state("minecraft:dirt"));
    put(&mut g, BlockPos::new(3, -59, 3), state("minecraft:poppy"));
    put_door(&mut g, BlockPos::new(3, -60, 6), "minecraft:oak_door");
    put(&mut g, BlockPos::new(3, -61, 6), state("minecraft:dirt"));
    a.drain();
    b.drain();
    assert!(CoreApi::set_block(&mut g, ABOVE, BlockState::AIR));
    assert!(is_air(&g, UP2));
    assert_eq!(dropped_of(&g, "minecraft:torch"), 1);
    assert_eq!(
        dropped_of(&g, "minecraft:dirt"),
        0,
        "the support itself drops nothing"
    );
    assert!(effects(&b.drain()).contains(&UP2));
    // A flower likewise.
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(3, -60, 3),
        stone()
    ));
    assert!(is_air(&g, BlockPos::new(3, -59, 3)));
    assert_eq!(dropped_of(&g, "minecraft:poppy"), 1);
    // And a door: one door item, both halves gone.
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(3, -61, 6),
        BlockState::AIR
    ));
    assert!(is_air(&g, BlockPos::new(3, -60, 6)) && is_air(&g, BlockPos::new(3, -59, 6)));
    assert_eq!(dropped_of(&g, "minecraft:oak_door"), 1);
}

// ---- 6. doors and levers by hand ----

#[test]
fn a_door_toggles_by_hand_with_a_sound_for_the_others_only() {
    let (mut g, mut a, mut b) = pair(GameMode::Survival);
    put_door(&mut g, ABOVE, "minecraft:oak_door");
    a.drain();
    b.drain();
    use_on(&a, ABOVE, Face::North);
    step(&mut g);
    for pos in [ABOVE, UP2] {
        assert!(has(g.block_at(pos).unwrap(), "open", "true"), "{pos:?}");
    }
    let (from_a, from_b) = (a.drain(), b.drain());
    for updates in [&from_a, &from_b] {
        let changes = block_changes(updates);
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert!(changes.iter().all(|(_, s)| has(*s, "open", "true")));
    }
    assert_eq!(sounds(&from_b), vec!["minecraft:block.wooden_door.open"]);
    assert!(sounds(&from_a).is_empty(), "the clicker plays it himself");
    // Clicking the upper half closes both.
    use_on(&a, UP2, Face::North);
    step(&mut g);
    for pos in [ABOVE, UP2] {
        assert!(has(g.block_at(pos).unwrap(), "open", "false"), "{pos:?}");
    }
    assert_eq!(
        sounds(&b.drain()),
        vec!["minecraft:block.wooden_door.close"]
    );
    a.drain();
}

#[test]
fn an_iron_door_does_not_toggle_by_hand() {
    let (mut g, mut a, mut b) = pair(GameMode::Survival);
    put_door(&mut g, ABOVE, "minecraft:iron_door");
    a.drain();
    b.drain();
    use_on(&a, ABOVE, Face::North);
    step(&mut g);
    for pos in [ABOVE, UP2] {
        assert!(has(g.block_at(pos).unwrap(), "open", "false"));
    }
    assert!(sounds(&b.drain()).is_empty());
    assert!(block_changes(&b.drain()).is_empty());
    a.drain();
}

#[test]
fn sneaking_with_an_item_places_instead_of_toggling() {
    let (mut g, a, _b) = pair(GameMode::Creative);
    put_door(&mut g, ABOVE, "minecraft:oak_door");
    hold(&mut g, &a, "minecraft:stone");
    player_mut(&mut g, &a).sneaking = true;
    use_on(&a, ABOVE, Face::East);
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(4, -60, 0)), Some(stone()));
    for pos in [ABOVE, UP2] {
        assert!(has(g.block_at(pos).unwrap(), "open", "false"));
    }
    // Sneaking with an empty hand still toggles.
    give(&mut g, &a, Slot::Inventory(0), None);
    use_on(&a, ABOVE, Face::North);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "open", "true"));
}

#[test]
fn a_cancelled_interact_prevents_the_toggle() {
    let (mut g, a, mut b, hooks) = hooked(GameMode::Survival);
    put_door(&mut g, ABOVE, "minecraft:oak_door");
    b.drain();
    hooks.lock().unwrap().cancel_interact = true;
    use_on(&a, ABOVE, Face::North);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "open", "false"));
    assert!(sounds(&b.drain()).is_empty());
    hooks.lock().unwrap().cancel_interact = false;
    use_on(&a, ABOVE, Face::North);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "open", "true"));
    assert_eq!(sounds(&b.drain()).len(), 1);
}

#[test]
fn a_lever_toggles_with_a_click_sound() {
    let (mut g, a, mut b) = pair(GameMode::Survival);
    let lever = with(
        state("minecraft:lever"),
        &[("face", "floor"), ("powered", "false")],
    );
    put(&mut g, ABOVE, lever);
    b.drain();
    use_on(&a, ABOVE, Face::Up);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "powered", "true"));
    let updates = b.drain();
    assert_eq!(sounds(&updates), vec!["minecraft:block.lever.click"]);
    assert_eq!(block_changes(&updates).len(), 1);
    use_on(&a, ABOVE, Face::Up);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "powered", "false"));
}

#[test]
fn redstone_iron_door_is_placed_open_and_power_on_its_upper_half_moves_both() {
    let (mut g, mut a, mut b) = pair(GameMode::Creative);
    let source = Face::East.offset(UP2);
    let power = state("minecraft:redstone_block");
    g.api_set_block(source, power);
    hold(&mut g, &a, "minecraft:iron_door");
    a.drain();
    b.drain();
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    for viewer in [&mut a, &mut b] {
        let updates = viewer.drain();
        let changes = block_changes(&updates);
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert!(
            changes
                .iter()
                .all(|(_, s)| has(*s, "open", "true") && has(*s, "powered", "true"))
        );
        assert!(sounds(&updates).is_empty());
    }
    for (input, expected, sound) in [
        (BlockState::AIR, "false", "minecraft:block.iron_door.close"),
        (power, "true", "minecraft:block.iron_door.open"),
    ] {
        g.api_set_block(source, input);
        for pos in [ABOVE, UP2] {
            let s = g.block_at(pos).unwrap();
            assert!(
                has(s, "open", expected) && has(s, "powered", expected),
                "{pos:?}"
            );
        }
        for viewer in [&mut a, &mut b] {
            assert_eq!(sounds(&viewer.drain()), vec![sound]);
        }
    }
}

#[test]
fn redstone_openables_allow_manual_override_until_power_changes() {
    for block in [
        "minecraft:oak_fence_gate",
        "minecraft:copper_trapdoor",
        "minecraft:oak_door",
    ] {
        let (mut g, a, mut b) = pair(GameMode::Creative);
        let source = Face::East.offset(ABOVE);
        hold(&mut g, &a, block);
        use_on(&a, GROUND, Face::Up);
        step(&mut g);
        assert_eq!(name_of(&g, ABOVE), block);
        g.api_set_block(source, state("minecraft:redstone_block"));
        let above = |g: &Game| g.block_at(ABOVE).unwrap();
        assert!(has(above(&g), "open", "true") && has(above(&g), "powered", "true"));
        use_on(&a, ABOVE, Face::North);
        step(&mut g);
        assert!(has(above(&g), "open", "false") && has(above(&g), "powered", "true"));
        g.api_set_block(Face::North.offset(ABOVE), stone());
        assert!(has(above(&g), "open", "false") && has(above(&g), "powered", "true"));
        b.drain();
        g.api_set_block(source, BlockState::AIR);
        assert!(has(above(&g), "open", "false") && has(above(&g), "powered", "false"));
        assert!(sounds(&b.drain()).is_empty());
        g.api_set_block(source, state("minecraft:redstone_block"));
        assert!(has(above(&g), "open", "true") && has(above(&g), "powered", "true"));
        assert_eq!(sounds(&b.drain()).len(), 1);
    }
}

#[test]
fn redstone_buttons_power_their_support_and_release_without_restarting_when_clicked_again() {
    for (button, duration, sound_family) in [
        ("stone_button", 20, "stone_button"),
        ("polished_blackstone_button", 20, "stone_button"),
        ("oak_button", 30, "wooden_button"),
        ("cherry_button", 30, "cherry_wood_button"),
    ] {
        let (mut g, mut a, mut b) = pair(GameMode::Creative);
        let button_pos = Face::West.offset(ABOVE);
        let trapdoor = Face::East.offset(ABOVE);
        put(&mut g, ABOVE, stone());
        g.api_set_block(trapdoor, state("minecraft:iron_trapdoor"));
        let item = format!("minecraft:{button}");
        hold(&mut g, &a, &item);
        use_on(&a, ABOVE, Face::West);
        step(&mut g);
        assert_eq!(name_of(&g, button_pos), item);
        assert!(has(g.block_at(button_pos).unwrap(), "face", "wall"));
        a.drain();
        b.drain();

        use_on(&a, button_pos, Face::West);
        step(&mut g);
        assert!(has(g.block_at(button_pos).unwrap(), "powered", "true"));
        assert!(has(g.block_at(trapdoor).unwrap(), "open", "true"));
        assert_eq!(
            sounds(&a.drain()),
            vec!["minecraft:block.iron_trapdoor.open"]
        );
        assert_eq!(
            sounds(&b.drain()),
            vec![
                "minecraft:block.iron_trapdoor.open".to_owned(),
                format!("minecraft:block.{sound_family}.click_on"),
            ]
        );

        use_on(&a, button_pos, Face::West);
        for _ in 1..duration - 1 {
            step(&mut g);
            assert!(has(g.block_at(button_pos).unwrap(), "powered", "true"));
        }
        assert!(sounds(&b.drain()).is_empty());
        assert!(is_air(&g, Face::West.offset(button_pos)));
        step(&mut g);
        assert!(has(g.block_at(button_pos).unwrap(), "powered", "false"));
        assert!(has(g.block_at(trapdoor).unwrap(), "open", "false"));
        for viewer in [&mut a, &mut b] {
            assert_eq!(
                sounds(&viewer.drain()),
                vec![
                    "minecraft:block.iron_trapdoor.close".to_owned(),
                    format!("minecraft:block.{sound_family}.click_off"),
                ]
            );
        }
    }
}

// ---- 7. breaking doors ----

fn door_world(mode: GameMode) -> (Game, Client) {
    let (mut g, a) = world(mode);
    put_door(&mut g, ABOVE, "minecraft:oak_door");
    (g, a)
}

#[test]
fn breaking_either_half_in_survival_drops_exactly_one_door() {
    for half in [ABOVE, UP2] {
        let (mut g, a) = door_world(GameMode::Survival);
        mine(&mut g, &a, half);
        assert!(is_air(&g, ABOVE) && is_air(&g, UP2), "{half:?}");
        assert_eq!(dropped_of(&g, "minecraft:oak_door"), 1, "{half:?}");
    }
}

#[test]
fn breaking_a_door_in_creative_removes_both_halves_without_a_drop() {
    for half in [ABOVE, UP2] {
        let (mut g, a) = door_world(GameMode::Creative);
        mine(&mut g, &a, half);
        assert!(is_air(&g, ABOVE) && is_air(&g, UP2), "{half:?}");
        assert!(g.items.is_empty(), "{half:?}");
    }
}

#[test]
fn replacing_a_door_half_through_the_api() {
    let (mut g, _a) = door_world(GameMode::Survival);
    assert!(CoreApi::set_block(&mut g, ABOVE, stone()));
    assert_eq!(g.block_at(ABOVE), Some(stone()));
    assert!(is_air(&g, UP2));
    assert!(g.items.is_empty(), "no drop");
    // The same door with other properties keeps the other half.
    let (mut g, _a) = door_world(GameMode::Survival);
    let lower = g.block_at(ABOVE).unwrap();
    let upper = g.block_at(UP2).unwrap();
    assert!(CoreApi::set_block(
        &mut g,
        ABOVE,
        with(lower, &[("open", "true")])
    ));
    assert!(has(g.block_at(ABOVE).unwrap(), "open", "true"));
    // The upper half follows (vanilla's door `updateShape` copies `open` from the lower half).
    assert_eq!(g.block_at(UP2), Some(with(upper, &[("open", "true")])));
    assert!(g.items.is_empty());
}

// ---- 8. interactive blocks without an implemented interaction ----

#[test]
fn a_furnace_swallows_the_click_unless_sneaking() {
    let (mut g, mut a) = world(GameMode::Survival);
    put(&mut g, ABOVE, state("minecraft:furnace"));
    hold(&mut g, &a, "minecraft:stone");
    a.drain();
    use_on(&a, ABOVE, Face::Up);
    step(&mut g);
    assert!(is_air(&g, UP2), "nothing placed");
    assert_eq!(
        player(&g, &a).inventory[0],
        some_stack("minecraft:stone", 8)
    );
    a.drain();
    player_mut(&mut g, &a).sneaking = true;
    use_on(&a, ABOVE, Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(UP2), Some(stone()));
    assert_eq!(
        player(&g, &a).inventory[0],
        some_stack("minecraft:stone", 7)
    );
}

// ---- 9. adventure mode ----

#[test]
fn adventure_opens_doors_but_cannot_place() {
    let (mut g, mut a, mut b) = pair(GameMode::Adventure);
    put_door(&mut g, ABOVE, "minecraft:oak_door");
    hold(&mut g, &a, "minecraft:stone");
    b.drain();
    use_on(&a, ABOVE, Face::North);
    step(&mut g);
    assert!(has(g.block_at(ABOVE).unwrap(), "open", "true"));
    assert_eq!(sounds(&b.drain()).len(), 1);
    let before = g.block_at(BlockPos::new(3, -60, 3));
    use_on(&a, BlockPos::new(3, -61, 3), Face::Up);
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(3, -60, 3)), before);
    assert!(is_air(&g, BlockPos::new(3, -60, 3)));
    assert_eq!(
        player(&g, &a).inventory[0],
        some_stack("minecraft:stone", 8)
    );
    a.drain();
}

#[test]
fn redstone_lever_wire_bend_and_comparator_use_the_player_action_path() {
    use composter_blocks::redstone::SignalView;
    let (mut g, mut a, mut b) = pair(GameMode::Creative);
    let y = -60;
    let at = |x, z| BlockPos::new(x, y, z);
    // Alice faces south: a comparator reads from the north and outputs south.
    for (item, x, z) in [
        ("lever", 2, -2),
        ("redstone", 3, -2),
        ("redstone", 3, -1),
        ("comparator", 3, 0),
        ("redstone", 3, 1),
    ] {
        hold(&mut g, &a, &format!("minecraft:{item}"));
        use_on(&a, Face::Down.offset(at(x, z)), Face::Up);
        step(&mut g);
        assert!(!is_air(&g, at(x, z)), "{item} placed");
    }
    let elbow = g.block_at(at(3, -2)).unwrap();
    assert!(
        has(elbow, "west", "side") && has(elbow, "south", "side") && has(elbow, "east", "none")
    );
    a.drain();
    b.drain();
    use_on(&a, at(2, -2), Face::Up);
    step(&mut g);
    assert!(has(g.block_at(at(3, -2)).unwrap(), "power", "15"));
    assert!(has(g.block_at(at(3, -1)).unwrap(), "power", "14"));
    assert_eq!(g.comparator_output(at(3, 0)), 0);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.comparator_output(at(3, 0)), 14);
    let lit = g.block_at(at(3, 1)).unwrap();
    assert!(has(lit, "power", "14"));
    for viewer in [&mut a, &mut b] {
        assert!(block_changes(&viewer.drain()).contains(&(at(3, 1), lit)));
    }
    g.api_set_block(at(4, 0), state("minecraft:redstone_block"));
    step(&mut g);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.comparator_output(at(3, 0)), 0);
    g.api_set_block(at(4, 0), BlockState::AIR);
    use_on(&a, at(3, 0), Face::Up);
    step(&mut g);
    assert!(has(g.block_at(at(3, 0)).unwrap(), "mode", "subtract"));
    step(&mut g);
    step(&mut g);
    assert_eq!(g.comparator_output(at(3, 0)), 14);
    g.api_set_block(Face::Down.offset(at(3, -2)), BlockState::AIR);
    assert!(is_air(&g, at(3, -2)));
    step(&mut g);
    step(&mut g);
    step(&mut g);
    assert_eq!(g.comparator_output(at(3, 0)), 0);
    assert!(has(g.block_at(at(3, 1)).unwrap(), "power", "0"));
}

#[test]
fn redstone_repeater_delay_lock_and_short_pulse() {
    let (mut g, a) = world(GameMode::Creative);
    let at = |x, z| BlockPos::new(x, -60, z);
    let repeater = with(state("minecraft:repeater"), &[("facing", "north")]);
    g.api_set_block(at(2, 0), repeater);
    use_on(&a, at(2, 0), Face::Up);
    step(&mut g);
    assert!(has(g.block_at(at(2, 0)).unwrap(), "delay", "2"));
    g.api_set_block(at(2, -1), state("minecraft:redstone_block"));
    g.api_set_block(at(2, -1), BlockState::AIR);
    for _ in 0..3 {
        step(&mut g);
        assert!(has(g.block_at(at(2, 0)).unwrap(), "powered", "false"));
    }
    step(&mut g);
    assert!(has(g.block_at(at(2, 0)).unwrap(), "powered", "true"));
    let side = with(repeater, &[("facing", "east")]);
    g.api_set_block(at(4, 0), state("minecraft:redstone_block"));
    g.api_set_block(at(3, 0), side);
    for _ in 0..5 {
        step(&mut g);
    }
    let locked = g.block_at(at(2, 0)).unwrap();
    assert!(has(locked, "locked", "true") && has(locked, "powered", "true"));
    g.api_set_block(at(3, 0), BlockState::AIR);
    for _ in 0..5 {
        step(&mut g);
    }
    assert!(has(g.block_at(at(2, 0)).unwrap(), "powered", "false"));
}

#[test]
fn redstone_dust_climbs_and_carries_power_across_chunk_boundaries() {
    let (mut g, _a) = world(GameMode::Creative);
    let at = |x, y| BlockPos::new(x, y, 0);
    let dust = state("minecraft:redstone_wire");
    g.api_set_block(at(16, -60), stone());
    g.api_set_block(at(15, -60), dust);
    g.api_set_block(at(16, -59), dust);
    g.api_set_block(at(14, -60), state("minecraft:redstone_block"));
    assert!(has(g.block_at(at(15, -60)).unwrap(), "east", "up"));
    assert!(has(g.block_at(at(16, -59)).unwrap(), "power", "14"));
    g.api_set_block(at(14, -60), BlockState::AIR);
    assert!(has(g.block_at(at(16, -59)).unwrap(), "power", "0"));
}

#[test]
fn redstone_comparator_subtracts_side_dust_and_reads_changing_chest_fullness() {
    use composter_blocks::redstone::SignalView;
    let (mut g, _a) = world(GameMode::Creative);
    let at = |x, z| BlockPos::new(x, -60, z);
    let pos = at(0, 0);
    let chest = at(0, -2);
    g.api_set_block(
        pos,
        with(
            state("minecraft:comparator"),
            &[("facing", "north"), ("mode", "subtract")],
        ),
    );
    g.api_set_block(at(0, -1), state("minecraft:redstone_block"));
    g.api_set_block(at(1, 0), state("minecraft:redstone_wire"));
    g.api_set_block(at(2, 0), state("minecraft:redstone_wire"));
    g.api_set_block(at(3, 0), state("minecraft:redstone_block"));
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(g.comparator_output(pos), 1); // 15 - 14
    g.api_set_block(at(1, 0), BlockState::AIR);
    g.api_set_block(at(0, -1), stone());
    g.api_set_block(chest, state("minecraft:chest"));
    let id = g.block_container_id(chest).unwrap();
    for i in 0..14 {
        assert!(g.set_container_item(id, i, some_stack("minecraft:stone", 64)));
    }
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(g.comparator_output(pos), 8);
    for i in 0..14 {
        assert!(g.set_container_item(id, i, None));
    }
    for _ in 0..3 {
        step(&mut g);
    }
    assert_eq!(g.comparator_output(pos), 0);
}

#[test]
fn redstone_queued_lever_action_reaches_each_vanilla_deadline() {
    use composter_blocks::redstone::SignalView;

    let (mut g, mut client) = world(GameMode::Survival);
    for (z, piston) in [(3, false), (9, true)] {
        let at = |x| BlockPos::new(x, 80, z);
        for x in 1..=9 {
            g.api_set_block(Face::Down.offset(at(x)), stone());
        }
        let lever = with(
            state("minecraft:lever"),
            &[("face", "floor"), ("facing", "east")],
        );
        g.api_set_block(at(2), lever);
        for x in [3, 4] {
            g.api_set_block(at(x), state("minecraft:redstone_wire"));
        }
        g.api_set_block(
            at(5),
            with(state("minecraft:comparator"), &[("facing", "west")]),
        );
        g.api_set_block(
            at(6),
            with(
                state("minecraft:repeater"),
                &[("facing", "west"), ("delay", "3")],
            ),
        );
        if piston {
            g.api_set_block(
                at(7),
                with(state("minecraft:sticky_piston"), &[("facing", "east")]),
            );
            g.api_set_block(at(8), state("minecraft:oak_planks"));
        } else {
            g.api_set_block(at(7), state("minecraft:redstone_lamp"));
        }
        for _ in 0..16 {
            step(&mut g);
            client.drain();
        }
        player_mut(&mut g, &client).position = Position {
            x: 2.5,
            y: 80.0,
            z: f64::from(z) - 1.5,
        };
        for on in [true, false] {
            // Packet handling occurs before the world clock advances. The state sampled
            // after this first complete tick is vanilla's t=1.
            use_on(&client, at(2), Face::Up);
            for elapsed in 1..=16 {
                step(&mut g);
                client.drain();
                let level = |x, key, value| has(g.block_at(at(x)).unwrap(), key, value);
                let expected = |deadline| {
                    if (elapsed >= deadline) == on {
                        "true"
                    } else {
                        "false"
                    }
                };
                assert!(level(2, "powered", expected(1)));
                assert!(level(3, "power", if on { "15" } else { "0" }));
                assert!(level(4, "power", if on { "14" } else { "0" }));
                assert_eq!(
                    g.comparator_output(at(5)),
                    if (elapsed >= 2) == on { 14 } else { 0 }
                );
                assert!(level(6, "powered", expected(8)));
                if piston {
                    let moving = &g.chunks.get(at(7).chunk()).unwrap().moving_pistons;
                    if (8..10).contains(&elapsed) {
                        assert_eq!(moving.len(), 2);
                        assert!(moving.iter().all(|m| m.current_step == elapsed - 7));
                    } else {
                        assert!(moving.is_empty());
                        assert!(level(7, "extended", expected(8)));
                        assert_eq!(
                            name_of(&g, at(if (elapsed >= 8) == on { 9 } else { 8 })),
                            "minecraft:oak_planks"
                        );
                    }
                } else {
                    assert!(level(7, "lit", expected(if on { 8 } else { 12 })));
                }
            }
        }
    }
}

#[test]
fn redstone_pressure_plates_use_entity_boxes_and_scheduled_release() {
    for (block, sound, item_triggers) in [
        ("stone_pressure_plate", "stone_pressure_plate", false),
        ("oak_pressure_plate", "wooden_pressure_plate", true),
    ] {
        let (mut g, mut client) = world(GameMode::Survival);
        let wire = Face::East.offset(ABOVE);
        let lamp = Face::West.offset(GROUND);
        g.api_set_block(GROUND, stone());
        g.api_set_block(lamp, state("minecraft:redstone_lamp"));
        g.api_set_block(wire, state("minecraft:redstone_wire"));
        g.api_set_block(ABOVE, state(&format!("minecraft:{block}")));
        client.drain();
        let powered = |g: &Game, on| {
            assert!(has(
                g.block_at(ABOVE).unwrap(),
                "powered",
                if on { "true" } else { "false" }
            ));
            assert!(has(
                g.block_at(lamp).unwrap(),
                "lit",
                if on { "true" } else { "false" }
            ));
            assert!(has(
                g.block_at(wire).unwrap(),
                "power",
                if on { "15" } else { "0" }
            ));
        };
        g.spawn_item_raw(
            Position {
                x: 3.5,
                y: -60.0,
                z: 0.5,
            },
            stack("minecraft:stone", 64),
            Velocity::default(),
            100,
        )
        .unwrap();
        step(&mut g);
        powered(&g, item_triggers);
        g.items.clear();
        for _ in 0..24 {
            step(&mut g);
        }
        powered(&g, false);
        client.drain();

        // The player's center is outside the cell, but the bounding box crosses
        // the inset trigger area. A spectator in the same location cannot press it.
        set_mode(&mut g, &client, GameMode::Spectator);
        client.mv(2.9);
        step(&mut g);
        powered(&g, false);
        set_mode(&mut g, &client, GameMode::Survival);
        client.mv(2.9);
        step(&mut g);
        powered(&g, true);
        assert!(sounds(&client.drain()).contains(&format!("minecraft:block.{sound}.click_on")));
        client.mv(1.5);
        for _ in 0..19 {
            step(&mut g);
            assert!(has(g.block_at(ABOVE).unwrap(), "powered", "true"));
        }
        step(&mut g);
        assert!(has(g.block_at(ABOVE).unwrap(), "powered", "false"));
        assert!(has(g.block_at(wire).unwrap(), "power", "0"));
        assert!(has(g.block_at(lamp).unwrap(), "lit", "true"));
        assert!(sounds(&client.drain()).contains(&format!("minecraft:block.{sound}.click_off")));
        for _ in 0..4 {
            step(&mut g);
        }
        powered(&g, false);
    }
}

#[test]
fn redstone_weighted_plates_count_entities_on_ten_tick_boundaries() {
    for (block, next, added_count) in [
        ("light_weighted_pressure_plate", "2", 1),
        ("heavy_weighted_pressure_plate", "2", 10),
    ] {
        let (mut g, _client) = world(GameMode::Survival);
        let wire = Face::East.offset(ABOVE);
        g.api_set_block(ABOVE, state(&format!("minecraft:{block}")));
        g.api_set_block(wire, state("minecraft:redstone_wire"));
        let spawn = |g: &mut Game| {
            g.spawn_item_raw(
                Position {
                    x: 3.5,
                    y: -60.0,
                    z: 0.5,
                },
                stack("minecraft:stone", 64),
                Velocity::default(),
                100,
            )
            .unwrap();
        };
        let power = |g: &Game, expected| {
            assert!(has(g.block_at(ABOVE).unwrap(), "power", expected));
            assert!(has(g.block_at(wire).unwrap(), "power", expected));
        };
        spawn(&mut g);
        step(&mut g);
        power(&g, "1");
        for _ in 0..added_count {
            spawn(&mut g);
        }
        for _ in 0..9 {
            step(&mut g);
            power(&g, "1");
        }
        step(&mut g);
        power(&g, next);
        g.items.clear();
        for _ in 0..9 {
            step(&mut g);
            power(&g, next);
        }
        step(&mut g);
        power(&g, "0");
    }
}

#[test]
fn redstone_lamp_updates_viewers_and_block_light_and_delays_turnoff() {
    let (mut g, _a, mut b) = pair(GameMode::Creative);
    let lamp = BlockPos::new(6, -60, 0);
    let wire = Face::West.offset(lamp);
    let source = Face::West.offset(wire);
    let light = |g: &Game| g.chunks.get(lamp.chunk()).unwrap().block_light(6, -60, 0);
    g.api_set_block(lamp, state("minecraft:redstone_lamp"));
    g.api_set_block(wire, state("minecraft:redstone_wire"));
    g.api_set_block(source, state("minecraft:redstone_block"));
    let on = g.block_at(lamp).unwrap();
    assert!(has(on, "lit", "true"));
    assert_eq!(light(&g), 15);
    assert!(block_changes(&b.drain()).contains(&(lamp, on)));
    g.api_set_block(source, BlockState::AIR);
    for _ in 0..3 {
        step(&mut g);
        assert_eq!(light(&g), 15);
    }
    step(&mut g);
    let off = g.block_at(lamp).unwrap();
    assert!(has(off, "lit", "false"));
    assert!(block_changes(&b.drain()).contains(&(lamp, off)));
    assert_eq!(light(&g), 0);
}

#[test]
fn redstone_newly_loaded_source_wakes_stale_dust_on_the_other_side_of_the_border() {
    let (mut g, _a) = world(GameMode::Creative);
    let source = BlockPos::new(16, -60, 0);
    let wire = BlockPos::new(15, -60, 0);
    // These low-level writes simulate stored block states before the source chunk arrives.
    put(&mut g, wire, state("minecraft:redstone_wire"));
    put(&mut g, source, state("minecraft:redstone_block"));
    g.chunks.circuit_loads.push_back(source.chunk());
    step(&mut g);
    assert!(has(g.block_at(wire).unwrap(), "power", "15"));
}

#[test]
fn redstone_isolated_dust_places_as_a_cross_and_toggles_to_a_dot() {
    let (mut g, a) = world(GameMode::Creative);
    hold(&mut g, &a, "minecraft:redstone");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    for expected in ["side", "none", "side"] {
        let wire = g.block_at(ABOVE).unwrap();
        for arm in ["north", "south", "east", "west"] {
            assert!(has(wire, arm, expected));
        }
        use_on(&a, ABOVE, Face::Up);
        step(&mut g);
    }
}

/// Advance only the game clock and the circuit pass, checking exact transition boundaries.
fn circuit_ticks(g: &mut Game, ticks: u64) {
    for _ in 0..ticks {
        g.ticks += 1;
        g.chunks.tick = g.ticks;
        g.tick_circuits();
        g.run_piston_events();
    }
}

#[test]
fn redstone_torch_item_placement_support_inversion_light_and_wall_direction() {
    let (mut g, a, mut viewer) = pair(GameMode::Creative);
    hold(&mut g, &a, "minecraft:redstone_torch");
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    let lit = state("minecraft:redstone_torch");
    assert_eq!(g.block_at(ABOVE), Some(lit));
    let light = |g: &Game| g.chunks.get(ABOVE.chunk()).unwrap().block_light(3, -60, 0);
    assert_eq!(light(&g), 7);
    g.api_set_block(GROUND, state("minecraft:redstone_block"));
    circuit_ticks(&mut g, 1);
    assert_eq!(light(&g), 7);
    circuit_ticks(&mut g, 1);
    assert_eq!(light(&g), 0);
    let off = with(lit, &[("lit", "false")]);
    assert!(block_changes(&viewer.drain()).contains(&(ABOVE, off)));
    g.api_set_block(GROUND, stone());
    circuit_ticks(&mut g, 2);
    assert_eq!(g.block_at(ABOVE), Some(lit));

    let support = BlockPos::new(3, -59, 2);
    let wall = Face::West.offset(support);
    g.api_set_block(support, stone());
    use_on(&a, support, Face::West);
    step(&mut g);
    let wall_lit = with(
        state("minecraft:redstone_wall_torch"),
        &[("facing", "west")],
    );
    assert_eq!(g.block_at(wall), Some(wall_lit));
    let top = Face::Up.offset(wall);
    g.api_set_block(top, stone());
    let above = Face::Up.offset(top);
    g.api_set_block(above, state("minecraft:redstone_lamp"));
    assert!(has(g.block_at(above).unwrap(), "lit", "true"));
    let behind = Face::East.offset(support);
    g.api_set_block(behind, state("minecraft:redstone_lamp"));
    assert!(has(g.block_at(behind).unwrap(), "lit", "false"));
    g.api_set_block(Face::West.offset(wall), state("minecraft:redstone_block"));
    circuit_ticks(&mut g, 2);
    assert_eq!(g.block_at(wall), Some(wall_lit));
    g.api_set_block(support, state("minecraft:redstone_block"));
    circuit_ticks(&mut g, 2);
    assert!(has(g.block_at(wall).unwrap(), "lit", "false"));
    g.api_set_block(support, BlockState::AIR);
    assert!(is_air(&g, wall));
}

#[test]
fn redstone_torch_burns_out_on_eighth_off_edge_and_restarts_after_160_ticks() {
    let (mut g, mut viewer) = world(GameMode::Creative);
    let lit = state("minecraft:redstone_torch");
    let off = with(lit, &[("lit", "false")]);
    g.api_set_block(ABOVE, lit);
    for cycle in 1..=8 {
        g.api_set_block(GROUND, state("minecraft:redstone_block"));
        circuit_ticks(&mut g, 2);
        assert_eq!(g.block_at(ABOVE), Some(off));
        assert_eq!(
            viewer
                .drain()
                .iter()
                .filter(|u| matches!(u, ViewUpdate::RedstoneTorchBurnout(p) if *p == ABOVE))
                .count(),
            usize::from(cycle == 8)
        );
        g.api_set_block(GROUND, stone());
        if cycle < 8 {
            circuit_ticks(&mut g, 2);
            assert_eq!(g.block_at(ABOVE), Some(lit));
        }
    }
    circuit_ticks(&mut g, 159);
    assert_eq!(g.block_at(ABOVE), Some(off));
    circuit_ticks(&mut g, 1);
    assert_eq!(g.block_at(ABOVE), Some(lit));
    g.api_set_block(GROUND, state("minecraft:redstone_block"));
    circuit_ticks(&mut g, 2);
    g.api_set_block(GROUND, stone());
    circuit_ticks(&mut g, 2);
    assert_eq!(g.block_at(ABOVE), Some(lit), "old toggles expired");
}

#[test]
fn redstone_observer_watches_only_front_changes_and_pulses_rear_for_two_ticks() {
    let (mut g, a) = world(GameMode::Creative);
    hold(&mut g, &a, "minecraft:observer");
    looking(&mut g, &a, 0.0);
    use_on(&a, GROUND, Face::Up);
    step(&mut g);
    let observer = with(state("minecraft:observer"), &[("facing", "south")]);
    let on = with(observer, &[("powered", "true")]);
    assert_eq!(g.block_at(ABOVE), Some(observer));
    let front = Face::South.offset(ABOVE);
    let rear = Face::North.offset(ABOVE);
    let side = Face::East.offset(ABOVE);
    g.api_set_block(side, state("minecraft:redstone_lamp"));
    g.api_set_block(rear, state("minecraft:redstone_wire"));
    circuit_ticks(&mut g, 3);
    assert_eq!(g.block_at(ABOVE), Some(observer));
    g.api_set_block(front, stone());
    circuit_ticks(&mut g, 1);
    assert_eq!(g.block_at(ABOVE), Some(observer));
    g.api_set_block(front, BlockState::AIR); // Coalesce while waiting for the rising edge.
    circuit_ticks(&mut g, 1);
    assert_eq!(g.block_at(ABOVE), Some(on));
    assert!(has(g.block_at(rear).unwrap(), "power", "15"));
    assert!(has(g.block_at(side).unwrap(), "lit", "false"));
    g.api_set_block(front, stone()); // Ignore while powered.
    circuit_ticks(&mut g, 1);
    assert_eq!(g.block_at(ABOVE), Some(on));
    circuit_ticks(&mut g, 1);
    assert_eq!(g.block_at(ABOVE), Some(observer));
    assert!(has(g.block_at(rear).unwrap(), "power", "0"));
    g.api_set_block(front, stone()); // Same-state writes and generic circuit wakes are silent.
    g.notify_circuits(front);
    circuit_ticks(&mut g, 3);
    assert_eq!(g.block_at(ABOVE), Some(observer));
    g.api_set_block(front, BlockState::AIR);
    g.api_set_block(ABOVE, BlockState::AIR);
    g.api_set_block(ABOVE, observer);
    circuit_ticks(&mut g, 2);
    assert_eq!(
        g.block_at(ABOVE),
        Some(observer),
        "replacement cannot inherit a pulse"
    );
}

#[test]
fn redstone_observer_detects_internal_lamp_state_edges_across_chunk_border() {
    let (mut g, _a) = world(GameMode::Creative);
    let lamp = BlockPos::new(16, -60, 0);
    let pos = Face::West.offset(lamp);
    let source = Face::East.offset(lamp);
    g.api_set_block(lamp, state("minecraft:redstone_lamp"));
    let observer = with(state("minecraft:observer"), &[("facing", "east")]);
    g.api_set_block(pos, observer);
    g.api_set_block(source, state("minecraft:redstone_block"));
    circuit_ticks(&mut g, 2);
    assert!(has(g.block_at(pos).unwrap(), "powered", "true"));
    g.api_set_block(source, BlockState::AIR);
    circuit_ticks(&mut g, 4);
    assert!(has(g.block_at(lamp).unwrap(), "lit", "false"));
    assert_eq!(g.block_at(pos), Some(observer));
    circuit_ticks(&mut g, 2);
    assert!(has(g.block_at(pos).unwrap(), "powered", "true"));
}

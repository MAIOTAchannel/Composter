//! Breaking blocks: the dig protocol and its time validation, the mining context, what the
//! other players see, drops, tool wear, the `PlayerInteract` events of the clicks, and the
//! per-tick bound, the loaded gate and the barrier of block actions.
//!
//! Flat world: the grass layer is y = -61, a player stands at (0.5, -60, 0.5) with the eyes at
//! y = -58.38. `TARGET` (above the ground, 2.5 blocks from the player) is where the blocks to
//! mine are put with `place_block`.

use composter_data::mining::MiningContext;
use composter_data::{blocks, enchantments, items, loot, mining};

use super::*;
use crate::extension::InteractAction;
use crate::session::{Enchantment, EquipmentSlot, HEAD_SLOT, ItemMeta};

const TARGET: BlockPos = BlockPos::new(3, -60, 0);
const OTHER: BlockPos = BlockPos::new(4, -60, 0);
/// The top layer of the flat world.
const GROUND: BlockPos = BlockPos::new(3, -61, 0);
/// Progress a finish needs (`ServerPlayerGameMode`: 0.7).
const FINISH_PROGRESS: f32 = 0.7;

// ---- helpers ----

fn state(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn dirt() -> BlockState {
    state("minecraft:dirt")
}

fn stone() -> BlockState {
    state("minecraft:stone")
}

/// A game with one loaded player in `mode`.
fn world(mode: GameMode) -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    (g, c)
}

#[test]
fn spawn_protection_denies_non_op_and_allows_op() {
    let (mut g, c) = world(GameMode::Creative);
    place_block(&mut g, TARGET, stone());
    let other = uuid::Uuid::from_u128(0x123456789);
    g.change_op(other, "operator", true);
    start(&c, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(stone()));
    let id = player(&g, &c).profile.uuid;
    g.change_op(id, "alice", true);
    start(&c, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
}

#[test]
fn spawn_protection_denies_placing_for_non_ops_and_shows_the_overlay() {
    let (mut g, c) = world(GameMode::Survival);
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:stone", 8));
    let other = uuid::Uuid::from_u128(0x123456789);
    g.change_op(other, "operator", true);
    let mut c = c;
    c.drain();
    let place = |g: &mut Game, c: &Client| {
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: GROUND,
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        });
        step(g);
    };
    place(&mut g, &c);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert!(c.drain().iter().any(|u| matches!(u, ViewUpdate::ActionBar(t) if t.contains("under spawn protection"))));
    let id = player(&g, &c).profile.uuid;
    g.change_op(id, "alice", true);
    place(&mut g, &c);
    assert_eq!(g.block_at(TARGET), Some(stone()));
}

fn enchanted(item: &str, enchants: &[(&str, u8)]) -> ItemStack {
    let mut s = stack(item, 1);
    s.meta = Some(Arc::new(ItemMeta {
        enchantments: enchants
            .iter()
            .map(|(name, level)| Enchantment {
                id: enchantments::id(name).unwrap_or_else(|| panic!("unknown enchantment {name}"))
                    as u16,
                level: *level,
            })
            .collect(),
        ..ItemMeta::default()
    }));
    s
}

/// Puts `item` into the selected (first) hotbar slot.
fn hold(g: &mut Game, c: &Client, item: Option<ItemStack>) {
    assert_eq!(player(g, c).held, 0);
    give(g, c, Slot::Inventory(0), item);
}

fn place_block(g: &mut Game, pos: BlockPos, block: BlockState) {
    assert!(g.set_block(pos, block), "{pos:?} changes");
}

fn start(c: &Client, pos: BlockPos) {
    c.send(ClientAction::DigStart {
        pos,
        face: Face::Up,
    });
}

fn finish(c: &Client, pos: BlockPos) {
    c.send(ClientAction::DigFinish {
        pos,
        face: Face::Up,
    });
}

fn idle(g: &mut Game, ticks: u32) {
    for _ in 0..ticks {
        step(g);
    }
}

/// `DigStart`, then `DigFinish` handled `k` ticks after the start's tick.
fn dig_for(g: &mut Game, c: &Client, pos: BlockPos, k: u32) {
    start(c, pos);
    if k == 0 {
        finish(c, pos);
        step(g);
    } else {
        step(g);
        idle(g, k - 1);
        finish(c, pos);
        step(g);
    }
}

/// What the game derives for a held stack (efficiency only; the rest comes from the player).
fn ctx_for(held: Option<&ItemStack>) -> MiningContext {
    let level = held
        .and_then(|s| s.meta.as_ref())
        .and_then(|m| {
            let id = enchantments::id("minecraft:efficiency")?;
            m.enchantments.iter().find(|e| u32::from(e.id) == id)
        })
        .map_or(0, |e| e.level);
    MiningContext {
        efficiency: level,
        ..MiningContext::default()
    }
}

fn rate(block: BlockState, held: Option<&ItemStack>, ctx: &MiningContext) -> f32 {
    mining::break_progress_per_tick(block, held.map(|s| s.item), ctx)
}

/// Fewest ticks `n` (counting the start's tick) with `rate * n >= 0.7`, in f32 like the server.
fn ticks_needed(rate: f32) -> u32 {
    assert!(rate > 0.0, "the block can be mined");
    let mut n = 1;
    while rate * (n as f32) < FINISH_PROGRESS {
        n += 1;
        assert!(n < 100_000);
    }
    n
}

/// Mines the block at `pos` with whatever the player holds, finishing as early as allowed.
fn mine(g: &mut Game, c: &Client, pos: BlockPos) {
    let block = g.block_at(pos).expect("loaded");
    let held = player(g, c).inventory[0].clone();
    let r = rate(block, held.as_ref(), &ctx_for(held.as_ref()));
    if r >= 1.0 {
        start(c, pos);
        step(g);
    } else {
        dig_for(g, c, pos, ticks_needed(r) - 1);
    }
}

/// Mines `block` with `held` in a fresh survival world, with `ctx` the context the game must
/// derive: a finish one tick before the boundary is refused (and ends the dig), the one at the
/// boundary is accepted. Returns the number of ticks needed.
fn check_boundary(
    held: Option<ItemStack>,
    block: BlockState,
    ctx: MiningContext,
    setup: impl Fn(&mut Game, &Client),
) -> u32 {
    let (mut g, mut c) = world(GameMode::Survival);
    hold(&mut g, &c, held.clone());
    setup(&mut g, &c);
    place_block(&mut g, TARGET, block);
    c.drain();
    let n = ticks_needed(rate(block, held.as_ref(), &ctx));
    if n >= 2 {
        dig_for(&mut g, &c, TARGET, n - 2);
        assert_eq!(
            target_changes(&c.drain()),
            vec![(TARGET, block)],
            "a finish {} ticks after the start is too early (needs {n} ticks of progress)",
            n - 2
        );
        assert_eq!(g.block_at(TARGET), Some(block));
        assert!(
            player(&g, &c).dig.is_none(),
            "the early finish ends the dig"
        );
    }
    dig_for(&mut g, &c, TARGET, n - 1);
    assert_eq!(
        target_changes(&c.drain()),
        vec![(TARGET, BlockState::AIR)],
        "a finish {} ticks after the start is accepted",
        n - 1
    );
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    n
}

/// The changes of the target block (fluids next to it may flow meanwhile).
fn target_changes(updates: &[ViewUpdate]) -> Vec<(BlockPos, BlockState)> {
    block_changes(updates)
        .into_iter()
        .filter(|(pos, _)| *pos == TARGET)
        .collect()
}

fn progress_updates(updates: &[ViewUpdate]) -> Vec<(i32, BlockPos, Option<u8>)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::BlockBreakProgress {
                breaker,
                pos,
                stage,
            } => Some((*breaker, *pos, *stage)),
            _ => None,
        })
        .collect()
}

fn effects(updates: &[ViewUpdate]) -> Vec<(BlockPos, BlockState)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::BlockBreakEffect { pos, state } => Some((*pos, *state)),
            _ => None,
        })
        .collect()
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

/// The dropped items lying in the world, as stacks.
fn dropped(g: &Game) -> Vec<ItemStack> {
    g.items.values().map(|i| i.stack.clone()).collect()
}

/// Items of kind `item` lying in the world or in the player's inventory.
fn total_of(g: &Game, c: &Client, item: u32) -> u32 {
    let lying: u32 = g
        .items
        .values()
        .filter(|i| i.stack.item == item)
        .map(|i| u32::from(i.stack.count))
        .sum();
    let carried: u32 = player(g, c)
        .inventory
        .iter()
        .flatten()
        .filter(|s| s.item == item)
        .map(|s| u32::from(s.count))
        .sum();
    lying + carried
}

/// A game with an extension that records every `BlockBreak` and `ItemSpawn`.
#[derive(Default)]
struct Seen {
    breaks: Vec<(BlockPos, BlockState, bool)>,
    spawns: Vec<(Position, ItemStack)>,
}

fn watched(
    mode: GameMode,
    extra: impl Fn(&mut Event) + Send + 'static,
) -> (Game, Client, Arc<Mutex<Seen>>) {
    let seen = Arc::new(Mutex::new(Seen::default()));
    let sink = Arc::clone(&seen);
    let (mut g, _log) = scripted(move |_, event| {
        match event {
            Event::BlockBreak {
                pos,
                state,
                drop_items,
                ..
            } => sink
                .lock()
                .unwrap()
                .breaks
                .push((*pos, *state, *drop_items)),
            Event::ItemSpawn {
                position, stack, ..
            } => sink.lock().unwrap().spawns.push((*position, stack.clone())),
            _ => {}
        }
        extra(event);
    });
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, mode);
    (g, c, seen)
}

/// Alice (the breaker), bob (views the same chunks) and far (a player who does not).
struct Table {
    g: Game,
    a: Client,
    b: Client,
    far: Client,
}

fn table(mode: GameMode) -> Table {
    let mut g = game(4, 4);
    let a = loaded(&mut g, "alice", 2);
    let b = loaded(&mut g, "bob", 2);
    let far = loaded(&mut g, "far", 2);
    far.walk_to(0.5, 200.5);
    settle(&mut g);
    set_mode(&mut g, &a, mode);
    let mut t = Table { g, a, b, far };
    t.drain();
    t
}

impl Table {
    fn drain(&mut self) {
        self.a.drain();
        self.b.drain();
        self.far.drain();
    }
}

// ---- creative breaking ----

#[test]
fn creative_break_changes_the_world_and_tells_every_viewer() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    set_mode(&mut g, &a, GameMode::Creative);
    a.drain();
    b.drain();
    start(&a, GROUND);
    step(&mut g);
    assert_eq!(g.block_at(GROUND), Some(BlockState::AIR));
    for c in [&mut a, &mut b] {
        let updates = c.drain();
        assert_eq!(block_changes(&updates), vec![(GROUND, BlockState::AIR)]);
        // The highest block of the column went from the grass layer to the dirt below.
        assert_eq!(light_updates(&updates), vec![GROUND.chunk()]);
    }
    assert!(g.chunks.get(GROUND.chunk()).unwrap().sky_light(3, -61, 0) == 15);
}

#[test]
fn light_is_only_sent_when_the_column_height_changes() {
    let (mut g, mut a) = world(GameMode::Creative);
    place_block(&mut g, TARGET, stone());
    step(&mut g);
    let updates = a.drain();
    assert_eq!(
        light_updates(&updates),
        vec![TARGET.chunk()],
        "the column got taller"
    );
    // Removing a block below the top does not touch the light.
    start(&a, GROUND);
    step(&mut g);
    let updates = a.drain();
    assert_eq!(block_changes(&updates), vec![(GROUND, BlockState::AIR)]);
    assert!(light_updates(&updates).is_empty());
}

#[test]
fn creative_break_rejections_resync_the_true_state() {
    let (mut g, mut a) = world(GameMode::Creative);
    let air = BlockPos::new(3, 10, 0);
    // Too far: the eyes are at about -58.4; a block 20 above is out of reach.
    let far = BlockPos::new(0, -61 + 20, 0);
    place_block(&mut g, far, stone());
    a.drain();
    start(&a, air);
    start(&a, far);
    step(&mut g);
    let updates = a.drain();
    assert_eq!(
        block_changes(&updates),
        vec![(air, BlockState::AIR), (far, stone())]
    );
    assert_eq!(g.block_at(far), Some(stone()));
    assert!(
        set_slots(&updates).is_empty(),
        "breaking does not involve the held slot"
    );
}

#[test]
fn reach_ends_between_five_and_six_blocks_from_the_player() {
    // The eyes are at (0.5, -58.38, 0.5): a block of the ground layer at x = 5 is 4.5 away
    // horizontally (inside 5.5), one at x = 6 is 5.5 away (squared distance over 5.5 squared).
    let (mut g, mut a) = world(GameMode::Creative);
    start(&a, BlockPos::new(5, -61, 0));
    start(&a, BlockPos::new(6, -61, 0));
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(5, -61, 0)), Some(BlockState::AIR));
    assert_eq!(
        g.block_at(BlockPos::new(6, -61, 0)),
        Some(BlockState::GRASS_BLOCK)
    );
    assert!(
        block_changes(&a.drain()).contains(&(BlockPos::new(6, -61, 0), BlockState::GRASS_BLOCK))
    );
}

#[test]
fn a_sneaking_player_reaches_from_lower_eyes() {
    // Sneaking lowers the eyes from 1.62 to 1.27: a block just inside the reach above the
    // player is outside it for a sneaking one.
    let top = BlockPos::new(0, -53, 0);
    let (mut g, a) = world(GameMode::Creative);
    place_block(&mut g, top, stone());
    start(&a, top);
    step(&mut g);
    assert_eq!(g.block_at(top), Some(BlockState::AIR), "standing: reached");
    place_block(&mut g, top, stone());
    a.send(ClientAction::SetSneaking(true));
    start(&a, top);
    step(&mut g);
    assert_eq!(g.block_at(top), Some(stone()), "sneaking: out of reach");
}

#[test]
fn breaking_outside_the_world_or_in_unloaded_chunks_changes_nothing() {
    let (mut g, mut a) = world(GameMode::Creative);
    // Unloaded chunk far away and out-of-height positions: no state to send, no crash.
    for pos in [
        BlockPos::new(100_000, -61, 0),
        BlockPos::new(0, 400, 0),
        BlockPos::new(0, -70, 0),
        BlockPos::new(i32::MAX, i32::MIN, i32::MAX),
    ] {
        start(&a, pos);
        finish(&a, pos);
        a.send(ClientAction::DigCancel { pos });
    }
    step(&mut g);
    assert!(block_changes(&a.drain()).is_empty());
    assert_eq!(g.chunks.len(), 25);
}

#[test]
fn creative_breaks_bedrock_and_barriers_and_ignores_the_finish() {
    let (mut g, mut a) = world(GameMode::Creative);
    let bedrock = BlockPos::new(3, -64, 0);
    place_block(&mut g, TARGET, state("minecraft:barrier"));
    a.drain();
    start(&a, bedrock);
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(bedrock), Some(BlockState::AIR));
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    a.drain();
    // The finish after a creative break (or without any start) changes nothing, not even a
    // correction: the client has nothing to undo.
    place_block(&mut g, TARGET, stone());
    a.drain();
    finish(&a, TARGET);
    a.send(ClientAction::DigCancel { pos: TARGET });
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(stone()));
    assert!(block_changes(&a.drain()).is_empty());
}

#[test]
fn a_creative_sword_breaks_nothing_and_resyncs() {
    let (mut g, mut a) = world(GameMode::Creative);
    let sword = items::id("minecraft:iron_sword").unwrap();
    assert!(!items::tool(sword).unwrap().can_destroy_blocks_in_creative);
    hold(&mut g, &a, some_stack("minecraft:iron_sword", 1));
    place_block(&mut g, TARGET, stone());
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(stone()));
    assert_eq!(block_changes(&a.drain()), vec![(TARGET, stone())]);
    assert!(g.items.is_empty());
    // A pickaxe in the same hand slot does break it.
    hold(&mut g, &a, some_stack("minecraft:wooden_pickaxe", 1));
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
}

#[test]
fn adventure_and_spectator_cannot_dig() {
    for mode in [GameMode::Adventure, GameMode::Spectator] {
        let (mut g, mut a) = world(mode);
        start(&a, GROUND);
        finish(&a, GROUND);
        step(&mut g);
        assert_eq!(
            g.block_at(GROUND),
            Some(BlockState::GRASS_BLOCK),
            "{mode:?}"
        );
        assert_eq!(
            block_changes(&a.drain()),
            vec![
                (GROUND, BlockState::GRASS_BLOCK),
                (GROUND, BlockState::GRASS_BLOCK)
            ],
            "{mode:?}: both actions are answered with the truth"
        );
        assert!(player(&g, &a).dig.is_none());
    }
}

// ---- survival: time validation ----

#[test]
fn survival_start_records_the_dig_and_breaks_nothing() {
    let (mut g, mut a) = world(GameMode::Survival);
    place_block(&mut g, TARGET, stone());
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(player(&g, &a).dig.map(|d| d.pos), Some(TARGET));
    assert_eq!(g.block_at(TARGET), Some(stone()));
    assert!(block_changes(&a.drain()).is_empty());
    assert!(g.items.is_empty());
}

#[test]
fn survival_finish_is_accepted_only_after_the_time_for_the_tool() {
    // Bare hand on stone: the wrong tool for the drops, so a hundredth of the hardness per
    // tick.
    let ctx = MiningContext::default();
    let hand = check_boundary(None, stone(), ctx, |_, _| {});
    assert!(hand > 100, "{hand}");
    let wood = check_boundary(
        some_stack("minecraft:wooden_pickaxe", 1),
        stone(),
        ctx,
        |_, _| {},
    );
    let stone_pick = check_boundary(
        some_stack("minecraft:stone_pickaxe", 1),
        stone(),
        ctx,
        |_, _| {},
    );
    assert!(
        hand > wood && wood > stone_pick && stone_pick > 1,
        "{hand} {wood} {stone_pick}"
    );
}

#[test]
fn an_efficiency_enchantment_on_the_held_tool_shortens_the_dig() {
    let plain = some_stack("minecraft:diamond_pickaxe", 1);
    let n_plain = check_boundary(plain.clone(), stone(), MiningContext::default(), |_, _| {});
    let fast = Some(enchanted(
        "minecraft:diamond_pickaxe",
        &[("minecraft:efficiency", 3)],
    ));
    let ctx = MiningContext {
        efficiency: 3,
        ..MiningContext::default()
    };
    let n_fast = check_boundary(fast, stone(), ctx, |_, _| {});
    assert!(n_fast < n_plain, "{n_fast} < {n_plain}");
    // Efficiency 5 on a diamond pickaxe: stone needs a single tick, so a finish sent in the
    // same tick as the start is accepted.
    let top = Some(enchanted(
        "minecraft:diamond_pickaxe",
        &[("minecraft:efficiency", 5)],
    ));
    let ctx = MiningContext {
        efficiency: 5,
        ..MiningContext::default()
    };
    assert_eq!(check_boundary(top, stone(), ctx, |_, _| {}), 1);
}

#[test]
fn efficiency_counts_only_on_the_held_stack() {
    // A better pickaxe in another hotbar slot changes nothing.
    let n_plain = check_boundary(
        some_stack("minecraft:wooden_pickaxe", 1),
        stone(),
        MiningContext::default(),
        |g, c| {
            let better = enchanted("minecraft:diamond_pickaxe", &[("minecraft:efficiency", 5)]);
            give(g, c, Slot::Inventory(1), Some(better));
        },
    );
    let same = check_boundary(
        some_stack("minecraft:wooden_pickaxe", 1),
        stone(),
        MiningContext::default(),
        |_, _| {},
    );
    assert_eq!(n_plain, same);
}

#[test]
fn instant_break_blocks_break_at_the_start() {
    let names = [
        "minecraft:short_grass",
        "minecraft:tall_grass",
        "minecraft:fern",
        "minecraft:torch",
        "minecraft:poppy",
        "minecraft:dandelion",
        "minecraft:brown_mushroom",
    ];
    for name in names {
        let block = state(name);
        assert_eq!(
            mining::break_ticks(block, None, &MiningContext::default()),
            Some(0),
            "{name}"
        );
        let (mut g, mut a) = world(GameMode::Survival);
        place_block(&mut g, TARGET, block);
        a.drain();
        start(&a, TARGET);
        step(&mut g);
        assert_eq!(g.block_at(TARGET), Some(BlockState::AIR), "{name}");
        assert_eq!(
            block_changes(&a.drain()),
            vec![(TARGET, BlockState::AIR)],
            "{name}"
        );
        assert!(player(&g, &a).dig.is_none(), "{name}: no dig to finish");
    }
}

#[test]
fn unbreakable_blocks_never_break_in_survival() {
    for name in ["minecraft:bedrock", "minecraft:barrier"] {
        let block = state(name);
        let (mut g, mut a) = world(GameMode::Survival);
        place_block(&mut g, TARGET, block);
        a.drain();
        start(&a, TARGET);
        step(&mut g);
        assert!(player(&g, &a).dig.is_none(), "{name}");
        assert_eq!(block_changes(&a.drain()), vec![(TARGET, block)], "{name}");
        // However long the client digs, a finish is refused.
        idle(&mut g, 300);
        finish(&a, TARGET);
        step(&mut g);
        assert_eq!(block_changes(&a.drain()), vec![(TARGET, block)], "{name}");
        assert_eq!(g.block_at(TARGET), Some(block), "{name}");
        assert!(g.items.is_empty());
    }
    // A finish for a dig that was started on a block that has since become unbreakable.
    let (mut g, mut a) = world(GameMode::Survival);
    place_block(&mut g, TARGET, dirt());
    start(&a, TARGET);
    step(&mut g);
    place_block(&mut g, TARGET, BlockState::BEDROCK);
    a.drain();
    idle(&mut g, 100);
    finish(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(BlockState::BEDROCK));
    assert!(block_changes(&a.drain()).contains(&(TARGET, BlockState::BEDROCK)));
}

#[test]
fn a_finish_for_another_position_is_refused_and_the_dig_stays() {
    let (mut g, mut a) = world(GameMode::Survival);
    place_block(&mut g, TARGET, dirt());
    place_block(&mut g, OTHER, dirt());
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    idle(&mut g, 100);
    finish(&a, OTHER);
    step(&mut g);
    assert_eq!(block_changes(&a.drain()), vec![(OTHER, dirt())]);
    assert_eq!(g.block_at(OTHER), Some(dirt()));
    assert_eq!(
        player(&g, &a).dig.map(|d| d.pos),
        Some(TARGET),
        "the dig in progress stays"
    );
    finish(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
}

#[test]
fn a_finish_without_a_start_is_refused() {
    let (mut g, mut a) = world(GameMode::Survival);
    place_block(&mut g, TARGET, dirt());
    a.drain();
    idle(&mut g, 100);
    finish(&a, TARGET);
    step(&mut g);
    assert_eq!(block_changes(&a.drain()), vec![(TARGET, dirt())]);
    assert_eq!(g.block_at(TARGET), Some(dirt()));
    // Nor after a cancel, nor a second time after an accepted one.
    start(&a, TARGET);
    step(&mut g);
    a.send(ClientAction::DigCancel { pos: TARGET });
    idle(&mut g, 100);
    a.drain();
    finish(&a, TARGET);
    step(&mut g);
    assert_eq!(block_changes(&a.drain()), vec![(TARGET, dirt())]);
    mine(&mut g, &a, TARGET);
    place_block(&mut g, TARGET, dirt());
    a.drain();
    finish(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(dirt()));
    assert_eq!(block_changes(&a.drain()), vec![(TARGET, dirt())]);
}

#[test]
fn a_second_start_elsewhere_abandons_the_first_dig() {
    let mut t = table(GameMode::Survival);
    place_block(&mut t.g, TARGET, dirt());
    place_block(&mut t.g, OTHER, dirt());
    t.drain();
    let breaker = player(&t.g, &t.a).entity_id;
    start(&t.a, TARGET);
    step(&mut t.g);
    idle(&mut t.g, 100);
    t.drain();
    start(&t.a, OTHER);
    step(&mut t.g);
    assert_eq!(player(&t.g, &t.a).dig.map(|d| d.pos), Some(OTHER));
    // The overlay of the first block is cleared for the observers; the breaker is told the
    // true state of it.
    assert_eq!(
        progress_updates(&t.b.drain()),
        vec![(breaker, TARGET, None), (breaker, OTHER, Some(0))]
    );
    assert!(progress_updates(&t.far.drain()).is_empty());
    let updates = t.a.drain();
    assert_eq!(block_changes(&updates), vec![(TARGET, dirt())]);
    assert!(
        progress_updates(&updates).is_empty(),
        "never to the breaker"
    );
    // Finishing the abandoned block is refused.
    finish(&t.a, TARGET);
    step(&mut t.g);
    assert_eq!(t.g.block_at(TARGET), Some(dirt()));
}

#[test]
fn a_cancel_clears_the_dig_and_only_for_that_position() {
    let mut t = table(GameMode::Survival);
    place_block(&mut t.g, TARGET, dirt());
    t.drain();
    let breaker = player(&t.g, &t.a).entity_id;
    start(&t.a, TARGET);
    step(&mut t.g);
    t.drain();
    t.a.send(ClientAction::DigCancel { pos: OTHER });
    step(&mut t.g);
    assert!(
        player(&t.g, &t.a).dig.is_some(),
        "another position: ignored"
    );
    assert!(
        progress_updates(&t.b.drain())
            .iter()
            .all(|(_, _, s)| s.is_some()),
        "no clearing"
    );
    t.a.send(ClientAction::DigCancel { pos: TARGET });
    step(&mut t.g);
    assert!(player(&t.g, &t.a).dig.is_none());
    assert_eq!(
        progress_updates(&t.b.drain()),
        vec![(breaker, TARGET, None)]
    );
    idle(&mut t.g, 100);
    finish(&t.a, TARGET);
    step(&mut t.g);
    assert_eq!(t.g.block_at(TARGET), Some(dirt()));
}

#[test]
fn survival_digging_out_of_reach_is_refused() {
    let (mut g, mut a) = world(GameMode::Survival);
    let far = BlockPos::new(0, -40, 0);
    place_block(&mut g, far, dirt());
    a.drain();
    start(&a, far);
    step(&mut g);
    assert!(player(&g, &a).dig.is_none());
    assert_eq!(block_changes(&a.drain()), vec![(far, dirt())]);
    // A dig started inside the reach and finished after the player moved away.
    place_block(&mut g, TARGET, dirt());
    start(&a, TARGET);
    step(&mut g);
    idle(&mut g, 30);
    player_mut(&mut g, &a).position.x = 40.5;
    a.drain();
    finish(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(dirt()));
    assert_eq!(block_changes(&a.drain()), vec![(TARGET, dirt())]);
    assert!(player(&g, &a).dig.is_none());
}

#[test]
fn digging_air_is_refused_and_a_dig_ends_when_the_block_is_gone() {
    let mut t = table(GameMode::Survival);
    start(&t.a, TARGET);
    step(&mut t.g);
    assert!(player(&t.g, &t.a).dig.is_none());
    assert_eq!(block_changes(&t.a.drain()), vec![(TARGET, BlockState::AIR)]);
    // Somebody else breaks the block under the dig: the overlay goes away on the next tick.
    place_block(&mut t.g, TARGET, dirt());
    t.drain();
    let breaker = player(&t.g, &t.a).entity_id;
    start(&t.a, TARGET);
    step(&mut t.g);
    t.b.drain();
    assert!(t.g.set_block(TARGET, BlockState::AIR));
    step(&mut t.g);
    assert!(player(&t.g, &t.a).dig.is_none());
    assert!(progress_updates(&t.b.drain()).contains(&(breaker, TARGET, None)));
}

// ---- the mining context from the player ----

#[test]
fn not_on_the_ground_mining_is_five_times_slower() {
    let on_ground = check_boundary(None, dirt(), MiningContext::default(), |_, _| {});
    let ctx = MiningContext {
        on_ground: false,
        ..MiningContext::default()
    };
    let airborne = check_boundary(None, dirt(), ctx, |g, c| {
        // A client reports leaving the ground with a movement packet.
        c.send(ClientAction::Move {
            position: Some(Position {
                x: 0.5,
                y: -60.0,
                z: 0.5,
            }),
            rotation: None,
            on_ground: false,
        });
        step(g);
        assert!(!player(g, c).on_ground);
    });
    assert!(airborne > 4 * on_ground, "{airborne} vs {on_ground}");
    assert!(airborne <= 5 * on_ground + 1, "{airborne} vs {on_ground}");
}

#[test]
fn eyes_in_water_slow_mining_five_times_unless_aqua_affinity() {
    // The eyes are in the block (0, -59, 0), the feet in (0, -60, 0).
    let eyes = BlockPos::new(0, -59, 0);
    let feet = BlockPos::new(0, -60, 0);
    let water = state("minecraft:water");
    let dry = check_boundary(None, dirt(), MiningContext::default(), |_, _| {});
    let wet_ctx = MiningContext {
        in_water: true,
        ..MiningContext::default()
    };
    let wet = check_boundary(None, dirt(), wet_ctx, |g, _| place_block(g, eyes, water));
    assert!(wet > 4 * dry && wet <= 5 * dry + 1, "{wet} vs {dry}");
    // Water only at the feet does not count.
    let feet_only = check_boundary(None, dirt(), MiningContext::default(), |g, _| {
        place_block(g, feet, water);
    });
    assert_eq!(feet_only, dry);
    // The helmet with aqua affinity cancels it.
    let aqua_ctx = MiningContext {
        in_water: true,
        aqua_affinity: true,
        ..MiningContext::default()
    };
    let with_helmet = check_boundary(None, dirt(), aqua_ctx, |g, c| {
        place_block(g, eyes, water);
        let helmet = enchanted("minecraft:iron_helmet", &[("minecraft:aqua_affinity", 1)]);
        give(g, c, Slot::Inventory(HEAD_SLOT), Some(helmet));
    });
    assert_eq!(with_helmet, dry);
    // Aqua affinity on something that is not worn (in the hand) does not.
    let in_hand = check_boundary(None, dirt(), wet_ctx, |g, c| {
        place_block(g, eyes, water);
        let helmet = enchanted("minecraft:iron_helmet", &[("minecraft:aqua_affinity", 1)]);
        give(g, c, Slot::Inventory(1), Some(helmet));
    });
    assert_eq!(in_hand, wet);
}

// ---- what the other players see ----

#[test]
fn crack_stages_go_to_the_other_viewers_only_when_the_stage_changes() {
    let mut t = table(GameMode::Survival);
    place_block(&mut t.g, TARGET, dirt());
    t.drain();
    let breaker = player(&t.g, &t.a).entity_id;
    let r = rate(dirt(), None, &MiningContext::default());
    let n = ticks_needed(r);
    assert!(n > 5, "a dig with several stages: {n}");
    let stage = |elapsed: u32| (((r * (elapsed + 1) as f32) * 10.0) as i32).clamp(0, 9) as u8;
    // The stages of the ticks 0..n-1 without repeats, then the overlay is cleared by the finish.
    let mut expected = Vec::new();
    for e in 0..n - 1 {
        if expected.last().map(|(_, _, s)| *s) != Some(Some(stage(e))) {
            expected.push((breaker, TARGET, Some(stage(e))));
        }
    }
    expected.push((breaker, TARGET, None));
    dig_for(&mut t.g, &t.a, TARGET, n - 1);
    assert_eq!(progress_updates(&t.b.drain()), expected);
    assert!(expected.len() > 3);
    assert!(
        progress_updates(&t.far.drain()).is_empty(),
        "not a viewer of the chunk"
    );
    assert!(
        progress_updates(&t.a.drain()).is_empty(),
        "never to the breaker"
    );
    assert_eq!(t.g.block_at(TARGET), Some(BlockState::AIR));
}

#[test]
fn crack_stages_stay_within_zero_to_nine() {
    let mut t = table(GameMode::Survival);
    place_block(&mut t.g, TARGET, dirt());
    t.drain();
    start(&t.a, TARGET);
    step(&mut t.g);
    // Far more progress than a block needs (the client just does not send the finish).
    idle(&mut t.g, 200);
    let stages: Vec<u8> = progress_updates(&t.b.drain())
        .into_iter()
        .map(|(_, _, s)| s.expect("no clearing yet"))
        .collect();
    assert_eq!(stages.first(), Some(&0));
    assert_eq!(stages.last(), Some(&9));
    assert!(stages.windows(2).all(|w| w[0] < w[1]), "{stages:?}");
}

#[test]
fn the_crack_is_cleared_when_the_breaker_leaves_or_disconnects() {
    for graceful in [true, false] {
        let Table {
            mut g,
            a,
            mut b,
            far: _far,
        } = table(GameMode::Survival);
        place_block(&mut g, TARGET, dirt());
        let breaker = player(&g, &a).entity_id;
        start(&a, TARGET);
        step(&mut g);
        b.drain();
        if graceful {
            a.send(ClientAction::Disconnected);
        } else {
            // The connection just drops: both channel ends close.
            drop(a);
        }
        step(&mut g);
        assert!(
            g.players.iter().all(|p| p.profile.name != "alice"),
            "alice is gone (graceful: {graceful})"
        );
        assert!(
            progress_updates(&b.drain()).contains(&(breaker, TARGET, None)),
            "graceful: {graceful}"
        );
    }
}

#[test]
fn the_crack_is_cleared_when_the_game_mode_leaves_survival() {
    let mut t = table(GameMode::Survival);
    place_block(&mut t.g, TARGET, dirt());
    t.drain();
    let breaker = player(&t.g, &t.a).entity_id;
    start(&t.a, TARGET);
    step(&mut t.g);
    t.b.drain();
    // Changing the game mode through the API ends the dig.
    let uuid = t.a.uuid;
    let (script, _log) = script(move |api, event| {
        if let Event::PlayerChat { .. } = event {
            api.set_game_mode(uuid, GameMode::Creative);
        }
    });
    t.g.set_extension(Some(Box::new(script)));
    t.g.start_extension();
    t.a.send(ClientAction::Chat("hello".into()));
    step(&mut t.g);
    assert!(player(&t.g, &t.a).dig.is_none());
    assert!(progress_updates(&t.b.drain()).contains(&(breaker, TARGET, None)));
}

#[test]
fn a_broken_block_shows_its_effect_to_the_other_viewers_only() {
    for mode in [GameMode::Survival, GameMode::Creative] {
        let mut t = table(mode);
        place_block(&mut t.g, TARGET, state("minecraft:short_grass"));
        t.drain();
        start(&t.a, TARGET);
        step(&mut t.g);
        assert_eq!(
            effects(&t.b.drain()),
            vec![(TARGET, state("minecraft:short_grass"))],
            "{mode:?}"
        );
        assert!(
            effects(&t.a.drain()).is_empty(),
            "{mode:?}: the breaker shows it itself"
        );
        assert!(effects(&t.far.drain()).is_empty(), "{mode:?}: not a viewer");
    }
    // After a timed dig as well, with the state that was there.
    let mut t = table(GameMode::Survival);
    place_block(&mut t.g, TARGET, dirt());
    t.drain();
    mine(&mut t.g, &t.a, TARGET);
    assert_eq!(effects(&t.b.drain()), vec![(TARGET, dirt())]);
    // A refused break shows no effect.
    t.a.drain();
    start(&t.a, TARGET);
    step(&mut t.g);
    assert!(effects(&t.b.drain()).is_empty());
}

// ---- drops ----

#[test]
fn creative_breaking_drops_nothing() {
    let (mut g, a, seen) = watched(GameMode::Creative, |_| {});
    place_block(&mut g, TARGET, stone());
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert!(g.items.is_empty());
    let seen = seen.lock().unwrap();
    assert_eq!(seen.breaks, vec![(TARGET, stone(), false)]);
    assert!(seen.spawns.is_empty());
}

#[test]
fn stone_drops_nothing_by_hand_and_cobblestone_with_a_pickaxe() {
    let (mut g, a, seen) = watched(GameMode::Survival, |_| {});
    place_block(&mut g, TARGET, stone());
    mine(&mut g, &a, TARGET);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert!(
        g.items.is_empty(),
        "the wrong tool for a block that needs one"
    );
    assert_eq!(seen.lock().unwrap().breaks, vec![(TARGET, stone(), false)]);

    hold(&mut g, &a, some_stack("minecraft:wooden_pickaxe", 1));
    place_block(&mut g, TARGET, stone());
    mine(&mut g, &a, TARGET);
    assert_eq!(dropped(&g), vec![stack("minecraft:cobblestone", 1)]);
    assert_eq!(seen.lock().unwrap().breaks[1], (TARGET, stone(), true));
}

#[test]
fn a_block_that_needs_no_tool_drops_with_any_hand() {
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    place_block(&mut g, TARGET, state("minecraft:grass_block"));
    mine(&mut g, &a, TARGET);
    assert_eq!(dropped(&g), vec![stack("minecraft:dirt", 1)]);
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    place_block(&mut g, TARGET, state("minecraft:oak_log"));
    mine(&mut g, &a, TARGET);
    assert_eq!(dropped(&g), vec![stack("minecraft:oak_log", 1)]);
}

#[test]
fn silk_touch_drops_the_block_itself() {
    let pick = enchanted("minecraft:stone_pickaxe", &[("minecraft:silk_touch", 1)]);
    let expected = loot::block_drops(
        stone(),
        &loot::LootContext::player(Some(pick.item), true, 0),
        &mut loot::SplitMix64(7),
    );
    assert_eq!(
        expected,
        vec![(item_id("minecraft:stone"), 1)],
        "the loot table says so"
    );
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    hold(&mut g, &a, Some(pick));
    place_block(&mut g, TARGET, stone());
    mine(&mut g, &a, TARGET);
    assert_eq!(dropped(&g), vec![stack("minecraft:stone", 1)]);
    // Without silk touch the same pickaxe gives cobblestone.
    hold(&mut g, &a, some_stack("minecraft:stone_pickaxe", 1));
    g.items.clear();
    place_block(&mut g, TARGET, stone());
    mine(&mut g, &a, TARGET);
    assert_eq!(dropped(&g), vec![stack("minecraft:cobblestone", 1)]);
}

#[test]
fn shears_and_hands_on_leaves() {
    // Shears keep the block.
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    hold(&mut g, &a, some_stack("minecraft:shears", 1));
    place_block(&mut g, TARGET, state("minecraft:oak_leaves"));
    mine(&mut g, &a, TARGET);
    assert_eq!(dropped(&g), vec![stack("minecraft:oak_leaves", 1)]);
    // By hand: a sapling, sticks or an apple now and then, never the block.
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    let allowed = [
        item_id("minecraft:oak_sapling"),
        item_id("minecraft:stick"),
        item_id("minecraft:apple"),
    ];
    for _ in 0..30 {
        place_block(&mut g, TARGET, state("minecraft:oak_leaves"));
        mine(&mut g, &a, TARGET);
    }
    assert!(
        g.items.values().all(|i| allowed.contains(&i.stack.item)),
        "{:?}",
        dropped(&g)
    );
}

#[test]
fn grass_plants_drop_seeds_or_with_shears_themselves() {
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    hold(&mut g, &a, some_stack("minecraft:shears", 1));
    place_block(&mut g, TARGET, state("minecraft:short_grass"));
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(dropped(&g), vec![stack("minecraft:short_grass", 1)]);
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    for _ in 0..40 {
        place_block(&mut g, TARGET, state("minecraft:short_grass"));
        start(&a, TARGET);
        step(&mut g);
    }
    let seeds = item_id("minecraft:wheat_seeds");
    assert!(
        g.items.values().all(|i| i.stack.item == seeds),
        "{:?}",
        dropped(&g)
    );
}

#[test]
fn double_plant_loot_requires_a_matching_half_in_the_world() {
    let above = BlockPos::new(TARGET.x, TARGET.y + 1, TARGET.z);
    for (name, drop) in [
        ("minecraft:tall_grass", "minecraft:short_grass"),
        ("minecraft:large_fern", "minecraft:fern"),
    ] {
        let lower = state(name);
        let upper = blocks::state_from_properties(name, &[("half", "upper")]).unwrap();
        for (bottom, top, mine_at, expected) in [
            (lower, upper, TARGET, vec![stack(drop, 2)]),
            (lower, upper, above, vec![stack(drop, 2)]),
            (lower, BlockState::AIR, TARGET, Vec::new()),
            (BlockState::AIR, upper, above, Vec::new()),
            (lower, lower, TARGET, Vec::new()),
            (lower, state("minecraft:stone"), TARGET, Vec::new()),
        ] {
            let (mut g, a, _) = watched(GameMode::Survival, |_| {});
            hold(&mut g, &a, some_stack("minecraft:shears", 1));
            if !bottom.is_air() {
                place_block(&mut g, TARGET, bottom);
            }
            if !top.is_air() {
                place_block(&mut g, above, top);
            }
            mine(&mut g, &a, mine_at);
            assert_eq!(g.block_at(mine_at), Some(BlockState::AIR));
            if bottom == lower && top == upper {
                assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
                assert_eq!(g.block_at(above), Some(BlockState::AIR));
            }
            assert_eq!(dropped(&g), expected, "{name} at {mine_at:?}");
        }
    }
}

#[test]
fn mining_a_wall_torch_spawns_the_shared_torch_loot() {
    let (mut g, a, _) = watched(GameMode::Survival, |_| {});
    place_block(&mut g, TARGET, state("minecraft:wall_torch"));
    mine(&mut g, &a, TARGET);
    assert_eq!(dropped(&g), vec![stack("minecraft:torch", 1)]);
}

#[test]
fn fortune_comes_from_the_held_stack_and_the_drops_are_deterministic() {
    let coal = item_id("minecraft:coal");
    let run = |fortune: u8| -> (u32, Vec<(Position, ItemStack)>) {
        let enchants: &[(&str, u8)] = if fortune > 0 {
            &[("minecraft:efficiency", 5), ("minecraft:fortune", fortune)]
        } else {
            &[("minecraft:efficiency", 5)]
        };
        let (mut g, a, seen) = watched(GameMode::Survival, |_| {});
        hold(
            &mut g,
            &a,
            Some(enchanted("minecraft:diamond_pickaxe", enchants)),
        );
        let ores: Vec<BlockPos> = (2..=4)
            .flat_map(|x| {
                (-3..=4).flat_map(move |z| [-60, -59, -58].map(move |y| BlockPos::new(x, y, z)))
            })
            .collect();
        assert_eq!(ores.len(), 72);
        for pos in &ores {
            place_block(&mut g, *pos, state("minecraft:coal_ore"));
        }
        // Two ticks of digging per ore: the finish of one and the start of the next share a tick.
        for (i, pos) in ores.iter().enumerate() {
            if i > 0 {
                finish(&a, ores[i - 1]);
            }
            start(&a, *pos);
            step(&mut g);
        }
        finish(&a, ores[ores.len() - 1]);
        idle(&mut g, 3);
        assert!(ores.iter().all(|p| g.block_at(*p) == Some(BlockState::AIR)));
        let total = total_of(&g, &a, coal);
        (total, seen.lock().unwrap().spawns.clone())
    };
    let (plain, _) = run(0);
    assert_eq!(plain, 72, "one coal per ore without fortune");
    let (lucky, spawns) = run(3);
    assert!((72..=288).contains(&lucky), "{lucky}");
    assert!(lucky > 72, "fortune 3 over 72 ores adds something: {lucky}");
    assert!(spawns.iter().all(|(_, s)| s.item == coal));
    // The same seed gives the same drops, down to the positions.
    let (again, again_spawns) = run(3);
    assert_eq!(again, lucky);
    assert_eq!(again_spawns, spawns);
}

#[test]
fn drops_appear_at_the_block_centre_with_the_pickup_delay() {
    let (mut g, a, seen) = watched(GameMode::Survival, |_| {});
    for _ in 0..10 {
        place_block(&mut g, TARGET, dirt());
        mine(&mut g, &a, TARGET);
    }
    let seen = seen.lock().unwrap();
    assert_eq!(seen.spawns.len(), 10);
    for (position, stack_) in &seen.spawns {
        assert_eq!(*stack_, stack("minecraft:dirt", 1));
        assert!((position.x - 3.5).abs() <= 0.25 + 1e-9, "{position:?}");
        assert!((position.z - 0.5).abs() <= 0.25 + 1e-9, "{position:?}");
        // The item box is 0.25 high and sits around the block centre.
        assert!(
            (position.y - (-60.0 + 0.5 - 0.125)).abs() <= 0.25 + 1e-9,
            "{position:?}"
        );
    }
    // Items that merged are one entity; the youngest one still has most of its delay.
    let newest = g
        .items
        .values()
        .max_by_key(|i| i.id)
        .expect("an item lies there");
    assert_eq!(
        newest.pickup_delay,
        crate::game::items::BLOCK_DROP_DELAY.saturating_sub(newest.ticks)
    );
}

#[test]
fn an_extension_that_withholds_the_drops_gets_no_entity() {
    let (mut g, a, seen) = watched(GameMode::Survival, |event| {
        if let Event::BlockBreak { drop_items, .. } = event {
            *drop_items = false;
        }
    });
    place_block(&mut g, TARGET, dirt());
    mine(&mut g, &a, TARGET);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert!(g.items.is_empty());
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen.breaks,
        vec![(TARGET, dirt(), true)],
        "the event saw the original value"
    );
    assert!(seen.spawns.is_empty());
}

// ---- BlockDropItemEvent and the experience of BlockBreakEvent ----

fn orb_points(g: &Game) -> i64 {
    g.orbs.values().map(|orb| i64::from(orb.value) * i64::from(orb.count)).sum()
}

#[test]
fn block_drop_items_tells_the_extension_what_falls_and_honours_its_edits() {
    // Untouched: the drop spawns after the event, through `ItemSpawn`.
    let order = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = Arc::clone(&order);
    let (mut g, a, seen) = watched(GameMode::Survival, move |event| match event {
        Event::Occurrence { kind: "block_drop_items", nums, stacks, strs, .. } => {
            log.lock().unwrap().push("drop_items".into());
            assert_eq!(strs.len(), 1, "the player");
            assert_eq!(nums[5] as usize, stacks.len());
            assert_eq!(nums[1..4], [3.0, -60.0, 0.0]);
        }
        Event::ItemSpawn { .. } => log.lock().unwrap().push("item_spawn".into()),
        _ => {}
    });
    place_block(&mut g, TARGET, dirt());
    mine(&mut g, &a, TARGET);
    assert_eq!(g.items.len(), 1);
    assert_eq!(*order.lock().unwrap(), ["drop_items", "item_spawn"]);
    assert_eq!(seen.lock().unwrap().spawns.len(), 1);

    // Removed from the list: nothing spawns, `ItemSpawn` does not even fire.
    let (mut g, a, seen) = watched(GameMode::Survival, |event| {
        if let Event::Occurrence { kind: "block_drop_items", stacks, .. } = event {
            stacks[0] = None;
        }
    });
    place_block(&mut g, TARGET, dirt());
    mine(&mut g, &a, TARGET);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert!(g.items.is_empty());
    assert!(seen.lock().unwrap().spawns.is_empty());

    // Cancelled: the same.
    let (mut g, a, _seen) = watched(GameMode::Survival, |event| {
        if let Event::Occurrence { kind: "block_drop_items", cancelled, .. } = event {
            *cancelled = true;
        }
    });
    place_block(&mut g, TARGET, dirt());
    mine(&mut g, &a, TARGET);
    assert!(g.items.is_empty());

    // A changed stack is what spawns.
    let (mut g, a, _seen) = watched(GameMode::Survival, |event| {
        if let Event::Occurrence { kind: "block_drop_items", stacks, .. } = event {
            stacks[0].as_mut().unwrap().count = 5;
        }
    });
    place_block(&mut g, TARGET, dirt());
    mine(&mut g, &a, TARGET);
    assert_eq!(g.items.values().map(|i| u32::from(i.stack.count)).sum::<u32>(), 5);
}

#[test]
fn a_block_without_drops_fires_no_drop_event() {
    let heard = Arc::new(Mutex::new(0));
    let count = Arc::clone(&heard);
    let (mut g, a, _seen) = watched(GameMode::Survival, move |event| {
        if matches!(event, Event::Occurrence { kind: "block_drop_items", .. }) {
            *count.lock().unwrap() += 1;
        }
    });
    // Stone by hand drops nothing.
    place_block(&mut g, TARGET, stone());
    mine(&mut g, &a, TARGET);
    assert!(g.items.is_empty());
    assert_eq!(*heard.lock().unwrap(), 0);
}

#[test]
fn the_experience_of_a_block_break_is_in_the_event_and_can_be_changed() {
    let rolled = Arc::new(Mutex::new(Vec::new()));
    let log = Arc::clone(&rolled);
    let (mut g, a, _seen) = watched(GameMode::Survival, move |event| {
        if let Event::BlockBreak { exp, .. } = event {
            log.lock().unwrap().push(*exp);
            *exp = 11;
        }
    });
    hold(&mut g, &a, some_stack("minecraft:wooden_pickaxe", 1));
    place_block(&mut g, TARGET, state("minecraft:coal_ore"));
    mine(&mut g, &a, TARGET);
    assert!((0..=2).contains(&rolled.lock().unwrap()[0]), "coal ore pays 0 to 2 points");
    assert_eq!(orb_points(&g), 11, "the plugin's amount became orbs");

    // `setDropItems(false)` keeps the loot but not the experience.
    let (mut g, a, _seen) = watched(GameMode::Survival, |event| {
        if let Event::BlockBreak { exp, drop_items, .. } = event {
            *exp = 4;
            *drop_items = false;
        }
    });
    hold(&mut g, &a, some_stack("minecraft:wooden_pickaxe", 1));
    place_block(&mut g, TARGET, state("minecraft:coal_ore"));
    mine(&mut g, &a, TARGET);
    assert!(g.items.is_empty());
    assert_eq!(orb_points(&g), 4);

    // Zero means no orbs.
    let (mut g, a, _seen) = watched(GameMode::Survival, |event| {
        if let Event::BlockBreak { exp, .. } = event {
            *exp = 0;
        }
    });
    hold(&mut g, &a, some_stack("minecraft:wooden_pickaxe", 1));
    place_block(&mut g, TARGET, state("minecraft:coal_ore"));
    mine(&mut g, &a, TARGET);
    assert_eq!(orb_points(&g), 0);
}

// ---- tool wear ----

/// A survival world whose extension withholds the drops (the wear tests break many blocks).
fn wear_world(held: ItemStack) -> (Game, Client) {
    let (mut g, c, _) = watched(GameMode::Survival, |event| {
        if let Event::BlockBreak { drop_items, .. } = event {
            *drop_items = false;
        }
    });
    hold(&mut g, &c, Some(held));
    (g, c)
}

/// An efficient shovel that breaks dirt at the start of the dig.
fn quick_shovel(extra: &[(&str, u8)]) -> ItemStack {
    let mut enchants = vec![("minecraft:efficiency", 5)];
    enchants.extend_from_slice(extra);
    enchanted("minecraft:diamond_shovel", &enchants)
}

#[test]
fn survival_wear_costs_the_damage_per_block_of_the_tool() {
    let cases = [
        ("minecraft:wooden_pickaxe", stone()),
        ("minecraft:iron_sword", dirt()),
        ("minecraft:wooden_shovel", dirt()),
    ];
    for (name, block) in cases {
        let id = item_id(name);
        let per_block = u16::from(items::tool(id).unwrap().damage_per_block);
        let (mut g, mut a) = world(GameMode::Survival);
        hold(&mut g, &a, some_stack(name, 1));
        place_block(&mut g, TARGET, block);
        a.drain();
        mine(&mut g, &a, TARGET);
        assert_eq!(g.block_at(TARGET), Some(BlockState::AIR), "{name}");
        let held = player(&g, &a).inventory[0].clone().expect("not broken");
        assert_eq!(held.damage, per_block, "{name}");
        assert_eq!(
            set_slots(&a.drain()),
            vec![(Slot::Inventory(0), Some(held))],
            "{name}: the client is told the new damage"
        );
    }
    assert_eq!(
        items::tool(item_id("minecraft:iron_sword"))
            .unwrap()
            .damage_per_block,
        2
    );
    assert_eq!(
        items::tool(item_id("minecraft:wooden_pickaxe"))
            .unwrap()
            .damage_per_block,
        1
    );
}

#[test]
fn every_worn_block_sends_the_held_slot_and_shows_observers_the_stack() {
    let mut t = table(GameMode::Survival);
    let shovel = quick_shovel(&[]);
    give(&mut t.g, &t.a, Slot::Inventory(0), Some(shovel));
    let entity = player(&t.g, &t.a).entity_id;
    t.drain();
    let spots = [TARGET, OTHER, BlockPos::new(5, -60, 0)];
    for pos in spots {
        place_block(&mut t.g, pos, dirt());
    }
    t.drain();
    for pos in spots {
        start(&t.a, pos);
    }
    step(&mut t.g);
    let damages: Vec<u16> = set_slots(&t.a.drain())
        .into_iter()
        .filter(|(s, _)| *s == Slot::Inventory(0))
        .map(|(_, item)| item.unwrap().damage)
        .collect();
    assert_eq!(damages, vec![1, 2, 3]);
    let seen: Vec<_> = equipment_updates(&t.b.drain())
        .into_iter()
        .filter(|(id, slot, _)| *id == entity && *slot == EquipmentSlot::MainHand)
        .collect();
    assert_eq!(seen.last().unwrap().2.as_ref().unwrap().damage, 3);
    assert!(equipment_updates(&t.far.drain()).is_empty());
}

#[test]
fn creative_does_not_wear_tools() {
    let (mut g, mut a) = world(GameMode::Creative);
    let pick = some_stack("minecraft:wooden_pickaxe", 1);
    hold(&mut g, &a, pick.clone());
    place_block(&mut g, TARGET, stone());
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert_eq!(player(&g, &a).inventory[0], pick);
    assert!(set_slots(&a.drain()).is_empty());
}

#[test]
fn unbreakable_stacks_and_blocks_without_hardness_do_not_wear_tools() {
    // `unbreakable` in the stack's meta.
    let mut shovel = quick_shovel(&[]);
    let mut meta = (**shovel.meta.as_ref().unwrap()).clone();
    meta.unbreakable = true;
    shovel.meta = Some(Arc::new(meta));
    let (mut g, mut a) = world(GameMode::Survival);
    hold(&mut g, &a, Some(shovel.clone()));
    place_block(&mut g, TARGET, dirt());
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert_eq!(player(&g, &a).inventory[0], Some(shovel));
    assert!(set_slots(&a.drain()).is_empty());
    // A block with hardness 0.
    let (mut g, mut a) = world(GameMode::Survival);
    hold(&mut g, &a, some_stack("minecraft:wooden_pickaxe", 1));
    for name in [
        "minecraft:short_grass",
        "minecraft:torch",
        "minecraft:poppy",
    ] {
        place_block(&mut g, TARGET, state(name));
        a.drain();
        start(&a, TARGET);
        step(&mut g);
        assert_eq!(g.block_at(TARGET), Some(BlockState::AIR), "{name}");
        assert_eq!(
            player(&g, &a).inventory[0].as_ref().unwrap().damage,
            0,
            "{name}"
        );
        assert!(set_slots(&a.drain()).is_empty(), "{name}");
    }
}

#[test]
fn items_without_a_tool_component_do_not_wear_and_a_hand_neither() {
    let bow = items::id("minecraft:bow").unwrap();
    assert!(items::max_damage(bow) > 0 && items::tool(bow).is_none());
    let (mut g, mut a) = world(GameMode::Survival);
    hold(&mut g, &a, some_stack("minecraft:bow", 1));
    place_block(&mut g, TARGET, dirt());
    a.drain();
    mine(&mut g, &a, TARGET);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert_eq!(player(&g, &a).inventory[0], some_stack("minecraft:bow", 1));
    assert!(set_slots(&a.drain()).is_empty());
}

#[test]
fn unbreaking_cancels_wear_with_the_chance_level_over_level_plus_one() {
    let shovel = quick_shovel(&[]);
    assert_eq!(
        mining::break_ticks(dirt(), Some(shovel.item), &ctx_for(Some(&shovel))),
        Some(0),
        "the test needs instantly broken dirt"
    );
    let wear = |extra: &[(&str, u8)]| {
        let (mut g, a) = wear_world(quick_shovel(extra));
        for _ in 0..10 {
            let spots: Vec<BlockPos> = (1..=4)
                .flat_map(|x| (-2..=1).map(move |z| BlockPos::new(x, -60, z)))
                .collect();
            for pos in &spots {
                place_block(&mut g, *pos, dirt());
            }
            for pos in &spots {
                start(&a, *pos);
            }
            step(&mut g);
        }
        player(&g, &a).inventory[0].as_ref().unwrap().damage
    };
    assert_eq!(wear(&[]), 160, "one point per block without unbreaking");
    let level3 = wear(&[("minecraft:unbreaking", 3)]);
    assert!(
        level3 > 0 && level3 < 80,
        "{level3}: about a quarter of 160"
    );
    let level1 = wear(&[("minecraft:unbreaking", 1)]);
    assert!(
        level1 > level3 && level1 < 120,
        "{level1}: about half of 160"
    );
    // The same game gives the same wear.
    assert_eq!(wear(&[("minecraft:unbreaking", 3)]), level3);
}

#[test]
fn a_tool_breaks_when_its_damage_reaches_the_maximum() {
    let mut t = table(GameMode::Survival);
    let id = item_id("minecraft:wooden_shovel");
    let max = items::max_damage(id);
    let entity = player(&t.g, &t.a).entity_id;
    let mut worn = enchanted("minecraft:wooden_shovel", &[("minecraft:efficiency", 5)]);
    // One point below the last one: survives the next block with damage max - 1 ...
    worn.damage = max - 2;
    give(&mut t.g, &t.a, Slot::Inventory(0), Some(worn));
    place_block(&mut t.g, TARGET, dirt());
    place_block(&mut t.g, OTHER, dirt());
    t.drain();
    start(&t.a, TARGET);
    step(&mut t.g);
    let held = player(&t.g, &t.a).inventory[0]
        .clone()
        .expect("still there");
    assert_eq!(held.damage, max - 1);
    t.drain();
    // ... and the one after it breaks it.
    start(&t.a, OTHER);
    step(&mut t.g);
    assert_eq!(player(&t.g, &t.a).inventory[0], None);
    assert_eq!(set_slots(&t.a.drain()), vec![(Slot::Inventory(0), None)]);
    let seen = equipment_updates(&t.b.drain());
    assert_eq!(
        seen.last(),
        Some(&(entity, EquipmentSlot::MainHand, None)),
        "observers see the empty hand"
    );
    assert!(equipment_updates(&t.far.drain()).is_empty());
    // The block still broke.
    assert_eq!(t.g.block_at(OTHER), Some(BlockState::AIR));
}

// ---- PlayerInteract ----

type Clicks = Arc<Mutex<Vec<(InteractAction, Hand, Option<BlockPos>, Option<Face>)>>>;

fn clicking(mode: GameMode, cancel: Option<InteractAction>) -> (Game, Client, Clicks, Log) {
    let clicks = Clicks::default();
    let sink = Arc::clone(&clicks);
    let uuid_slot = Arc::new(Mutex::new(None::<Uuid>));
    let check = Arc::clone(&uuid_slot);
    let (mut g, log) = scripted(move |_, event| {
        if let Event::PlayerInteract {
            player,
            action,
            hand,
            pos,
            face,
            cancelled,
        } = event
        {
            if let Some(expected) = *check.lock().unwrap() {
                assert_eq!(*player, expected);
            }
            sink.lock().unwrap().push((*action, *hand, *pos, *face));
            if Some(*action) == cancel {
                *cancelled = true;
            }
        }
    });
    let c = loaded(&mut g, "alice", 2);
    *uuid_slot.lock().unwrap() = Some(c.uuid);
    set_mode(&mut g, &c, mode);
    (g, c, clicks, log)
}

#[test]
fn the_four_kinds_of_clicks_fire_interact_events_with_their_fields() {
    let (mut g, a, clicks, _) = clicking(GameMode::Creative, None);
    place_block(&mut g, TARGET, stone());
    a.send(ClientAction::DigStart {
        pos: TARGET,
        face: Face::West,
    });
    a.send(ClientAction::SwingArm);
    a.send(ClientAction::UseItemOn {
        hand: Hand::Off,
        pos: GROUND,
        face: Face::North,
        cursor: [0.5, 1.0, 0.0],
    });
    a.send(ClientAction::UseItem { hand: Hand::Main });
    a.send(ClientAction::UseItem { hand: Hand::Off });
    step(&mut g);
    assert_eq!(
        *clicks.lock().unwrap(),
        vec![
            (
                InteractAction::LeftClickBlock,
                Hand::Main,
                Some(TARGET),
                Some(Face::West)
            ),
            (InteractAction::LeftClickAir, Hand::Main, None, None),
            (
                InteractAction::RightClickBlock,
                Hand::Off,
                Some(GROUND),
                Some(Face::North)
            ),
            (InteractAction::RightClickAir, Hand::Main, None, None),
            (InteractAction::RightClickAir, Hand::Off, None, None),
        ]
    );
}

#[test]
fn the_left_click_fires_before_the_dig_starts() {
    let (mut g, a, _, log) = clicking(GameMode::Creative, None);
    place_block(&mut g, TARGET, stone());
    start(&a, TARGET);
    step(&mut g);
    let events: Vec<String> = entries(&log)
        .into_iter()
        .filter(|e| e.starts_with("interact") || e == "break")
        .collect();
    assert_eq!(events, vec!["interact:LeftClickBlock", "break"]);
}

#[test]
fn a_cancelled_left_click_never_starts_a_dig() {
    let (mut g, mut a, clicks, log) =
        clicking(GameMode::Survival, Some(InteractAction::LeftClickBlock));
    place_block(&mut g, TARGET, dirt());
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    assert!(player(&g, &a).dig.is_none());
    assert_eq!(
        block_changes(&a.drain()),
        vec![(TARGET, dirt())],
        "the client is corrected"
    );
    idle(&mut g, 50);
    finish(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(dirt()));
    assert_eq!(count(&log, "break"), 0);
    assert_eq!(clicks.lock().unwrap().len(), 1);
    // Creative: no break either.
    set_mode(&mut g, &a, GameMode::Creative);
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(dirt()));
    assert_eq!(count(&log, "break"), 0);
}

// ---- views of changes ----

#[test]
fn late_joiners_get_the_changed_chunk_and_old_snapshots_stay_old() {
    let (mut g, a) = world(GameMode::Creative);
    let before = Arc::clone(g.chunks.get(GROUND.chunk()).unwrap());
    start(&a, GROUND);
    step(&mut g);
    assert_eq!(before.get_block(3, -61, 0), BlockState::GRASS_BLOCK);

    let mut late = join(&mut g, "carol", 2);
    late.send(ClientAction::Loaded);
    settle(&mut g);
    let loads: Vec<_> = late
        .drain()
        .into_iter()
        .filter_map(|u| match u {
            ViewUpdate::ChunkLoad(c) if c.pos == GROUND.chunk() => Some(c),
            _ => None,
        })
        .collect();
    assert_eq!(loads.len(), 1);
    assert_eq!(loads[0].get_block(3, -61, 0), BlockState::AIR);
}

#[test]
fn chunk_edits_never_alter_a_snapshot_a_frontend_holds() {
    let (mut g, _a) = world(GameMode::Creative);
    let held = Arc::clone(g.chunks.get(GROUND.chunk()).unwrap());
    assert!(g.set_block(GROUND, BlockState::AIR));
    assert_eq!(held.get_block(3, -61, 0), BlockState::GRASS_BLOCK);
    assert_eq!(g.block_at(GROUND), Some(BlockState::AIR));
    assert!(!g.set_block(GROUND, BlockState::AIR), "no-op change");
}

#[test]
fn changes_reach_only_players_who_view_the_chunk() {
    let mut t = table(GameMode::Creative);
    assert!(t.g.set_block(GROUND, BlockState::AIR));
    assert_eq!(block_changes(&t.a.drain()).len(), 1);
    assert_eq!(block_changes(&t.b.drain()).len(), 1);
    assert!(block_changes(&t.far.drain()).is_empty());
    assert!(light_updates(&t.far.drain()).is_empty());
    // A dig in a chunk the far player does not view reaches nobody there either.
    start(&t.a, TARGET);
    place_block(&mut t.g, TARGET, stone());
    step(&mut t.g);
    assert!(block_changes(&t.far.drain()).is_empty());
}

// ---- commands ----

#[test]
fn unknown_commands_are_answered_and_throttled() {
    let (mut g, mut a) = world(GameMode::Survival);
    let mut b = loaded(&mut g, "bob", 2);
    a.send(ClientAction::Command("no_such_command".into()));
    a.send(ClientAction::Command("  ".into()));
    a.send(ClientAction::Command("x".repeat(MAX_COMMAND_CHARS + 1)));
    step(&mut g);
    let msgs: Vec<_> = a
        .drain()
        .into_iter()
        .filter(|u| is_message(u, "Unknown command"))
        .collect();
    assert_eq!(
        msgs.len(),
        1,
        "blank and over-long lines are dropped silently"
    );
    assert!(
        messages(&b.drain()).is_empty(),
        "the reply goes to the sender only"
    );
    // Commands count against the spam throttle like chat.
    for _ in 0..20 {
        a.send(ClientAction::Command("spam".into()));
    }
    step(&mut g);
    assert!(
        g.players.iter().all(|p| p.profile.name != "alice"),
        "kicked for spam"
    );
}

// ---- block action gates ----

#[test]
fn block_actions_per_tick_are_bounded() {
    let (mut g, mut a) = world(GameMode::Creative);
    let grid: Vec<BlockPos> = (-2..=2)
        .flat_map(|x| (-1..=2).map(move |z| BlockPos::new(x, -61, z)))
        .collect();
    assert_eq!(grid.len(), 20);
    for pos in &grid {
        start(&a, *pos);
    }
    step(&mut g);
    let broken = grid
        .iter()
        .filter(|p| g.block_at(**p) == Some(BlockState::AIR))
        .count();
    assert_eq!(broken, MAX_BLOCK_ACTIONS_PER_TICK as usize);
    // The first ones were handled in order; the rest were resent with their true state.
    for pos in &grid[..broken] {
        assert_eq!(g.block_at(*pos), Some(BlockState::AIR));
    }
    let updates = a.drain();
    let resent = block_changes(&updates)
        .into_iter()
        .filter(|(_, s)| *s == BlockState::GRASS_BLOCK)
        .count();
    assert_eq!(resent, 4);
    assert!(
        set_slots(&updates)
            .iter()
            .any(|(s, _)| *s == Slot::Inventory(0)),
        "the held slot is resent with a dropped action"
    );
    // The budget is per tick.
    start(&a, BlockPos::new(3, -61, 0));
    step(&mut g);
    assert_eq!(g.block_at(BlockPos::new(3, -61, 0)), Some(BlockState::AIR));
}

#[test]
fn finishes_and_placements_share_the_per_tick_bound_with_starts() {
    let (mut g, mut a) = world(GameMode::Survival);
    place_block(&mut g, TARGET, dirt());
    a.drain();
    start(&a, TARGET);
    for _ in 0..MAX_BLOCK_ACTIONS_PER_TICK {
        a.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: GROUND,
            face: Face::Up,
            cursor: [0.5; 3],
        });
    }
    finish(&a, TARGET);
    step(&mut g);
    // The start was the first action; the finish was the 18th, dropped and answered.
    assert!(player(&g, &a).dig.is_some());
    assert!(block_changes(&a.drain()).contains(&(TARGET, dirt())));
}

#[test]
fn block_actions_before_the_client_loaded_are_ignored() {
    let mut g = game(4, 4);
    let mut a = join(&mut g, "alice", 2);
    step(&mut g);
    a.drain();
    set_mode(&mut g, &a, GameMode::Creative);
    start(&a, GROUND);
    finish(&a, GROUND);
    a.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: GROUND,
        face: Face::Up,
        cursor: [0.5; 3],
    });
    step(&mut g);
    assert_eq!(g.block_at(GROUND), Some(BlockState::GRASS_BLOCK));
    assert!(block_changes(&a.drain()).is_empty());
    // Once loaded, the same action works.
    a.send(ClientAction::Loaded);
    start(&a, GROUND);
    step(&mut g);
    assert_eq!(g.block_at(GROUND), Some(BlockState::AIR));
}

#[test]
fn sync_is_answered_after_the_updates_of_the_tick() {
    let (mut g, mut a) = world(GameMode::Creative);
    start(&a, GROUND);
    a.send(ClientAction::Sync(7));
    start(&a, BlockPos::new(4, -61, 0));
    step(&mut g);
    let updates = a.drain();
    let change = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::BlockChange { pos, .. } if *pos == GROUND))
        .unwrap();
    let synced = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::Synced(7)))
        .unwrap();
    let last_change = updates
        .iter()
        .rposition(|u| matches!(u, ViewUpdate::BlockChange { .. }))
        .unwrap();
    // The barrier is answered at the end of the tick: after every block change and the
    // coalesced light update the tick's actions caused.
    let light = updates
        .iter()
        .position(|u| matches!(u, ViewUpdate::LightUpdate(_)))
        .expect("the column height changed");
    assert!(change < last_change && last_change < light && light < synced);
    assert_eq!(updates.len() - 1, synced, "nothing queued after the answer");
}

#[test]
fn creative_slots_are_refused_outside_creative_mode() {
    let (mut g, mut a) = world(GameMode::Survival);
    give(
        &mut g,
        &a,
        Slot::Inventory(6),
        some_stack("minecraft:stone", 7),
    );
    a.drain();
    a.send(ClientAction::CreativeSetSlot {
        slot: Slot::Inventory(6),
        item: some_stack("minecraft:stone", 64),
    });
    a.send(ClientAction::CreativeSetSlot {
        slot: Slot::Inventory(7),
        item: some_stack("minecraft:stone", 64),
    });
    step(&mut g);
    let inv = &player(&g, &a).inventory;
    assert_eq!(inv[6], some_stack("minecraft:stone", 7));
    assert_eq!(inv[7], None);
    assert_eq!(
        set_slots(&a.drain()),
        vec![
            (Slot::Inventory(6), some_stack("minecraft:stone", 7)),
            (Slot::Inventory(7), None)
        ]
    );
}

#[test]
fn a_game_mode_change_during_the_break_event_stops_the_break() {
    let (mut g, _log) = scripted(|api, event| {
        if let Event::BlockBreak { player, .. } = event {
            api.set_game_mode(*player, GameMode::Adventure);
        }
    });
    let mut a = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &a, GameMode::Creative);
    place_block(&mut g, TARGET, stone());
    a.drain();
    start(&a, TARGET);
    step(&mut g);
    assert_eq!(
        g.block_at(TARGET),
        Some(stone()),
        "the player is no longer allowed to break"
    );
    assert!(block_changes(&a.drain()).contains(&(TARGET, stone())));
    assert!(g.items.is_empty());
}

fn enable_spawn_protection_for_other_op(g: &mut Game) {
    let other = uuid::Uuid::from_u128(0x123456789abcdef);
    g.change_op(other, "operator", true);
}

#[test]
fn spawn_protection_denies_hanging_and_leash_knot_actions() {
    let (mut g, mut c) = world(GameMode::Survival);
    enable_spawn_protection_for_other_op(&mut g);

    // Placing item_frame, glow_item_frame, painting against TARGET is denied.
    place_block(&mut g, TARGET, stone());
    for (slot_idx, item_name) in [
        (0u8, "minecraft:item_frame"),
        (1, "minecraft:glow_item_frame"),
        (2, "minecraft:painting"),
    ] {
        give(&mut g, &c, Slot::Inventory(slot_idx), some_stack(item_name, 1));
        c.send(ClientAction::SetHeldSlot(slot_idx));
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: TARGET,
            face: Face::West,
            cursor: [0.0, 0.5, 0.5],
        });
        step(&mut g);
        assert!(g.hangings.is_empty(), "{item_name} placement must be blocked");
        assert!(
            c.drain()
                .iter()
                .any(|u| matches!(u, ViewUpdate::ActionBar(t) if t.contains("under spawn protection"))),
            "{item_name} should show spawn protection message"
        );
    }

    // Existing item_frame & glow_item_frame cannot be interacted with or attacked by non-op.
    let alice = player(&g, &c).profile.uuid;
    g.change_op(alice, "alice", true);
    let wall2 = BlockPos::new(3, -60, 2);
    place_block(&mut g, wall2, stone());
    c.send(ClientAction::SetHeldSlot(0));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: TARGET,
        face: Face::West,
        cursor: [0.0, 0.5, 0.5],
    });
    step(&mut g);
    c.send(ClientAction::SetHeldSlot(1));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: wall2,
        face: Face::West,
        cursor: [0.0, 0.5, 0.5],
    });
    step(&mut g);
    let mut ids: Vec<i32> = g.hangings.keys().copied().collect();
    ids.sort_unstable();
    assert_eq!(ids.len(), 2, "op should place both frames");
    let (frame_id, glow_id) = (ids[0], ids[1]);
    g.change_op(alice, "alice", false);

    give(&mut g, &c, Slot::Inventory(3), some_stack("minecraft:apple", 1));
    c.send(ClientAction::SetHeldSlot(3));
    c.send(ClientAction::InteractMob {
        target: frame_id,
        hand: Hand::Main,
    });
    c.send(ClientAction::Attack { target: frame_id });
    c.send(ClientAction::Attack { target: glow_id });
    step(&mut g);
    assert!(g.hangings.contains_key(&frame_id));
    assert!(g.hangings.contains_key(&glow_id));

    // Leash knot: lead on fence is blocked, and existing knot interact/attack is blocked for non-op.
    let fence_pos = BlockPos::new(2, -60, -1);
    place_block(&mut g, fence_pos, state("minecraft:oak_fence"));
    let knot_id = g.get_or_create_knot(fence_pos).expect("knot");
    give(&mut g, &c, Slot::Inventory(4), some_stack("minecraft:lead", 1));
    c.send(ClientAction::SetHeldSlot(4));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: fence_pos,
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(&mut g);
    assert!(
        c.drain()
            .iter()
            .any(|u| matches!(u, ViewUpdate::ActionBar(t) if t.contains("under spawn protection")))
    );
    assert!(!g.interact_special(0, knot_id, false));
    assert!(!g.interact_special(0, knot_id, true));
    assert!(g.specials.contains_key(&knot_id));

    // Operator can break the leash knot.
    g.change_op(alice, "alice", true);
    assert!(g.interact_special(0, knot_id, true));
    assert!(!g.specials.contains_key(&knot_id));
}

#[test]
fn spawn_protection_denies_minecart_but_allows_boat_and_throwables() {
    let (mut g, c) = world(GameMode::Survival);
    enable_spawn_protection_for_other_op(&mut g);

    // Minecart placement on a rail inside spawn protection is denied for non-op.
    let rail_pos = BlockPos::new(3, -60, 2);
    place_block(&mut g, rail_pos, state("minecraft:rail"));
    give(&mut g, &c, Slot::Inventory(0), some_stack("minecraft:minecart", 1));
    c.send(ClientAction::SetHeldSlot(0));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: rail_pos,
        face: Face::Up,
        cursor: [0.5, 0.1, 0.5],
    });
    step(&mut g);
    assert!(g.vehicles.is_empty(), "minecart placement must be blocked");

    // Boat placement via UseItemWithRotation (air/water raycast) is NOT blocked by spawn protection (matches Java BoatItem.use).
    give(&mut g, &c, Slot::Inventory(1), some_stack("minecraft:oak_boat", 1));
    c.send(ClientAction::SetHeldSlot(1));
    c.send(ClientAction::UseItemWithRotation {
        hand: Hand::Main,
        rotation: crate::session::Rotation {
            yaw: -90.0,
            pitch: 30.0,
        },
    });
    step(&mut g);
    assert_eq!(g.vehicles.len(), 1, "boat placement should succeed");

    // Thrown items (ender_pearl, snowball, egg) are allowed to be thrown.
    for (slot_idx, item_name) in [
        (2u8, "minecraft:ender_pearl"),
        (3, "minecraft:snowball"),
        (4, "minecraft:egg"),
    ] {
        give(&mut g, &c, Slot::Inventory(slot_idx), some_stack(item_name, 1));
        c.send(ClientAction::SetHeldSlot(slot_idx));
        c.send(ClientAction::UseItemWithRotation {
            hand: Hand::Main,
            rotation: crate::session::Rotation {
                yaw: -90.0,
                pitch: 0.0,
            },
        });
    }
    step(&mut g);
    assert!(!g.projectiles.is_empty(), "throwables should spawn");

    // Projectile block-break on decorated_pot inside spawn protection is blocked for non-op.
    let owner = player(&g, &c).entity_id;
    place_block(&mut g, OTHER, state("minecraft:decorated_pot"));
    g.projectile_hit_block(crate::session::ProjectileKind::Snowball, owner, 1.5, OTHER);
    assert_eq!(
        g.block_at(OTHER),
        Some(state("minecraft:decorated_pot")),
        "snowball must not break decorated_pot under spawn protection"
    );

    // Operator can place minecart and break pot with snowball.
    let alice = player(&g, &c).profile.uuid;
    g.change_op(alice, "alice", true);
    c.send(ClientAction::SetHeldSlot(0));
    c.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: rail_pos,
        face: Face::Up,
        cursor: [0.5, 0.1, 0.5],
    });
    step(&mut g);
    assert_eq!(g.vehicles.len(), 2, "op should place minecart");
    g.projectile_hit_block(crate::session::ProjectileKind::Snowball, owner, 1.5, OTHER);
    assert_eq!(g.block_at(OTHER), Some(BlockState::AIR));
}

#[test]
fn spawn_protection_denies_tool_and_block_interactions() {
    let (mut g, mut c) = world(GameMode::Survival);
    enable_spawn_protection_for_other_op(&mut g);

    // Tool interactions: flint_and_steel, fire_charge, bone_meal, shears, brush, axe, hoe, shovel.
    let cases = [
        ("minecraft:obsidian", "minecraft:flint_and_steel"),
        ("minecraft:obsidian", "minecraft:fire_charge"),
        ("minecraft:grass_block", "minecraft:bone_meal"),
        ("minecraft:pumpkin", "minecraft:shears"),
        ("minecraft:suspicious_sand", "minecraft:brush"),
        ("minecraft:oak_log", "minecraft:iron_axe"),
        ("minecraft:dirt", "minecraft:iron_hoe"),
        ("minecraft:grass_block", "minecraft:iron_shovel"),
    ];
    for (block_name, item_name) in cases {
        let before = state(block_name);
        g.set_block(TARGET, before);
        give(&mut g, &c, Slot::Inventory(0), some_stack(item_name, 1));
        c.send(ClientAction::SetHeldSlot(0));
        c.drain();
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: TARGET,
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        });
        step(&mut g);
        assert_eq!(g.block_at(TARGET), Some(before), "{item_name} on {block_name} must be blocked");
        assert!(
            c.drain()
                .iter()
                .any(|u| matches!(u, ViewUpdate::ActionBar(t) if t.contains("under spawn protection"))),
            "{item_name} on {block_name} must show spawn protection message"
        );
    }

    // Block interactions: lectern, jukebox, flower_pot, decorated_pot, chiseled_bookshelf,
    // composter, respawn_anchor, beacon, bell, note_block, oak_sign.
    let block_cases = [
        ("minecraft:lectern", "minecraft:writable_book"),
        ("minecraft:jukebox", "minecraft:music_disc_cat"),
        ("minecraft:flower_pot", "minecraft:poppy"),
        ("minecraft:decorated_pot", "minecraft:apple"),
        ("minecraft:chiseled_bookshelf", "minecraft:book"),
        ("minecraft:composter", "minecraft:wheat"),
        ("minecraft:respawn_anchor", "minecraft:glowstone"),
        ("minecraft:beacon", "minecraft:air"),
        ("minecraft:bell", "minecraft:air"),
        ("minecraft:note_block", "minecraft:air"),
        ("minecraft:oak_sign", "minecraft:air"),
    ];
    for (block_name, item_name) in block_cases {
        let before = state(block_name);
        g.set_block(TARGET, before);
        if item_name == "minecraft:air" {
            let slot = g.hand_slot(0, Hand::Main);
            g.players[0].inventory[slot] = None;
        } else {
            give(&mut g, &c, Slot::Inventory(0), some_stack(item_name, 1));
        }
        c.send(ClientAction::SetHeldSlot(0));
        c.drain();
        c.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: TARGET,
            face: Face::West,
            cursor: [0.0, 0.5, 0.5],
        });
        step(&mut g);
        assert_eq!(g.block_at(TARGET), Some(before), "using {block_name} must be blocked");
        assert!(g.players[0].window.is_none(), "{block_name} must not open a window");
        assert!(
            c.drain()
                .iter()
                .any(|u| matches!(u, ViewUpdate::ActionBar(t) if t.contains("under spawn protection"))),
            "using {block_name} must show spawn protection message"
        );
    }
}

#[test]
fn leash_knot_attack_respects_invulnerable_and_entity_drops_rule() {
    let (mut g, _c) = world(GameMode::Survival);
    let fence_pos = BlockPos::new(2, -60, -1);
    place_block(&mut g, fence_pos, state("minecraft:oak_fence"));

    // Invulnerable leash knot cannot be broken by Survival, but can by Creative.
    let knot_id = g.get_or_create_knot(fence_pos).expect("knot");
    g.specials.get_mut(&knot_id).expect("knot").common.invulnerable = true;
    assert!(!g.interact_special(0, knot_id, true), "survival must not break invulnerable knot");
    assert!(g.specials.contains_key(&knot_id));
    g.players[0].game_mode = GameMode::Creative;
    assert!(g.interact_special(0, knot_id, true), "creative breaks invulnerable knot");
    assert!(!g.specials.contains_key(&knot_id));

    // entity_drops=false suppresses lead drops when breaking a leash knot.
    g.players[0].game_mode = GameMode::Survival;
    let cow_kind = composter_data::entities::id("minecraft:cow").expect("cow");
    for (drops_enabled, expected_leads) in [(false, 0usize), (true, 1usize)] {
        g.items.clear();
        g.set_game_rule(
            composter_world::gamerules::Rule::EntityDrops,
            composter_world::gamerules::RuleValue::Bool(drops_enabled),
        );
        let knot_id = g.get_or_create_knot(fence_pos).expect("knot");
        let mob_id = g.spawn_mob(cow_kind, Position { x: 2.5, y: -60.0, z: -1.5 }).expect("cow");
        g.mobs
            .get_mut(&mob_id)
            .expect("cow")
            .common
            .extra
            .insert(
                "leash",
                composter_nbt::Tag::IntArray(vec![fence_pos.x, fence_pos.y, fence_pos.z]),
            );
        assert!(g.interact_special(0, knot_id, true));
        let leads = g
            .items
            .values()
            .filter(|it| composter_data::items::name(it.stack.item) == Some("minecraft:lead"))
            .count();
        assert_eq!(leads, expected_leads, "entity_drops={drops_enabled}");
    }
}

#[test]
fn adventure_break_checks_current_tool_and_never_bypasses_events_or_protection() {
    let tool = crate::game::commands::parse_item_spec(
        "diamond_pickaxe[can_break={blocks:stone}]",
    ).unwrap();
    let (mut g, c, seen) = watched(GameMode::Adventure, |event| {
        if let Event::BlockBreak { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    place_block(&mut g, TARGET, stone());
    hold(&mut g, &c, Some(tool.clone()));
    g.change_op(uuid::Uuid::from_u128(123), "operator", true);
    mine(&mut g, &c, TARGET);
    assert!(seen.lock().unwrap().breaks.is_empty());
    g.change_op(uuid::Uuid::from_u128(123), "operator", false);
    mine(&mut g, &c, TARGET);
    assert_eq!(seen.lock().unwrap().breaks.len(), 1);
    assert_eq!(g.block_at(TARGET), Some(stone()));
    assert_eq!(player(&g, &c).inventory[0], Some(tool.clone()));

    let (mut g, c) = world(GameMode::Adventure);
    place_block(&mut g, TARGET, stone());
    hold(&mut g, &c, Some(tool.clone()));
    start(&c, TARGET);
    step(&mut g);
    assert!(player(&g, &c).dig.is_some());
    hold(&mut g, &c, some_stack("minecraft:diamond_pickaxe", 1));
    idle(&mut g, 10);
    assert!(player(&g, &c).dig.is_none());
    finish(&c, TARGET);
    step(&mut g);
    assert_eq!(g.block_at(TARGET), Some(stone()));
    hold(&mut g, &c, Some(tool));
    mine(&mut g, &c, TARGET);
    assert_eq!(g.block_at(TARGET), Some(BlockState::AIR));
    assert_eq!(player(&g, &c).inventory[0].as_ref().unwrap().damage, 1);
}

#[test]
fn adventure_foreign_dimension_and_border_do_not_grant_access() {
    let (mut g, c) = world(GameMode::Adventure);
    let tool = crate::game::commands::parse_item_spec("diamond_pickaxe[can_break={blocks:stone}]").unwrap();
    place_block(&mut g, TARGET, stone());
    hold(&mut g, &c, Some(tool));
    // The same coordinates in the loaded server dimension do not entitle
    // a player belonging to another dimension to change them.
    let i = index_of(&g, &c);
    g.players[i].dim = composter_world::Dimension::Nether;
    g.dig_start(i, TARGET, Face::Up);
    assert!(g.players[i].dig.is_none());
    g.players[i].dim = composter_world::Dimension::Overworld;
    g.set_border_size(composter_world::Dimension::Overworld, 4.0, 0);
    mine(&mut g, &c, TARGET);
    assert_eq!(g.block_at(TARGET), Some(stone()));
}

//! Light: computed on the workers for every chunk, stitched across borders, kept up to date by
//! block changes and fanned out as coalesced `LightUpdate`s.

use std::collections::HashMap;

use composter_world::{LightEngine, LightWorld};

use super::*;
use crate::game::pipeline::DataProps;

fn glowstone() -> BlockState {
    composter_data::blocks::default_state("minecraft:glowstone").unwrap()
}

#[test]
fn an_in_flight_snapshot_keeps_the_latest_light_until_eviction() {
    let storage = MemStorage::default();
    let mut g = game_with(
        config(1, 2),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let border = BlockPos::new(0, -60, 8);
    let first = BlockPos::new(-1, -60, 8);
    let moved = BlockPos::new(-2, -60, 8);
    let read = |g: &Game| block_light(g.chunks.get(border.chunk()).unwrap(), border);
    for pos in [border, first] {
        g.chunks.acquire(pos.chunk());
        assert!(g.chunks.ensure(pos.chunk()));
    }
    g.chunks.set_block(first, glowstone()).unwrap();
    assert_eq!(read(&g), 14);
    g.chunks.release(first.chunk());
    storage.gate.close();
    // Queue the original snapshot, then move the source before the writer can finish.
    let pending = g.chunks.sweep(false);
    let a = g.chunks.set_block(first, BlockState::AIR);
    let b = g.chunks.set_block(moved, glowstone());
    let waiting = g.chunks.sweep(false);
    storage.gate.open();
    assert!(pending.is_empty() && waiting.is_empty());
    a.unwrap();
    b.unwrap();
    assert_eq!(read(&g), 13);
    assert!(g.chunks.wait_idle());
    assert_eq!(storage.block(first), Some(glowstone()));
    assert!(g.chunks.sweep(false).is_empty());
    assert_eq!(read(&g), 13);
    assert!(g.chunks.wait_idle());
    assert_eq!(storage.block(first), Some(BlockState::AIR));
    assert_eq!(storage.block(moved), Some(glowstone()));
    assert_eq!(g.chunks.sweep(false), [first.chunk()]);
    assert_eq!(read(&g), 0);
    assert!(g.chunks.ensure(first.chunk()));
    assert_eq!(read(&g), 13);
    assert_eq!(storage.saved(-1, 0), 2);
}

fn stone() -> BlockState {
    composter_data::blocks::default_state("minecraft:stone").unwrap()
}

fn cp(x: i32, z: i32) -> ChunkPos {
    ChunkPos { x, z }
}

fn local(chunk: &Chunk, pos: BlockPos) -> (usize, i32, usize) {
    assert_eq!(pos.chunk(), chunk.pos);
    ((pos.x & 15) as usize, pos.y, (pos.z & 15) as usize)
}

fn block_light(chunk: &Chunk, pos: BlockPos) -> u8 {
    let (x, y, z) = local(chunk, pos);
    chunk.block_light(x, y, z)
}

fn sky_light(chunk: &Chunk, pos: BlockPos) -> u8 {
    let (x, y, z) = local(chunk, pos);
    chunk.sky_light(x, y, z)
}

fn wipe_light(chunk: &mut Chunk) {
    for s in &mut chunk.sections {
        s.sky_light = None;
        s.block_light = None;
    }
}

/// The loaded world of the reference computation.
struct RefWorld(HashMap<ChunkPos, Chunk>);

impl LightWorld for RefWorld {
    fn chunk(&self, pos: ChunkPos) -> Option<&Chunk> {
        self.0.get(&pos)
    }
    fn chunk_mut(&mut self, pos: ChunkPos) -> Option<&mut Chunk> {
        self.0.get_mut(&pos)
    }
}

/// Lights the given chunks one at a time with the engine, as if they arrived in this order.
fn reference(chunks: Vec<Chunk>) -> HashMap<ChunkPos, Chunk> {
    let mut engine = LightEngine::new();
    let mut world = RefWorld(HashMap::new());
    for mut chunk in chunks {
        wipe_light(&mut chunk);
        engine.light_chunk(&mut chunk, &DataProps);
        let pos = chunk.pos;
        world.0.insert(pos, chunk);
        engine.stitch_chunk(&mut world, &DataProps, pos);
    }
    world.0
}

/// Each chunk at most once, and `must` among them. The engine may report a chunk whose light
/// was rewritten to the same values, and a lamp's light reaches the neighbouring chunks.
fn assert_light_updates(updates: &[ViewUpdate], must: &[ChunkPos]) {
    let lights = light_updates(updates);
    let unique: std::collections::HashSet<ChunkPos> = lights.iter().copied().collect();
    assert_eq!(unique.len(), lights.len(), "once per chunk: {lights:?}");
    for pos in must {
        assert!(unique.contains(pos), "{pos:?} in {lights:?}");
    }
}

fn same_light(a: &Chunk, b: &Chunk) -> bool {
    a.sky_light_layers().eq(b.sky_light_layers())
        && a.block_light_layers().eq(b.block_light_layers())
}

/// What a client shows: the last snapshot of every chunk it has.
#[derive(Default)]
struct View(HashMap<ChunkPos, Arc<Chunk>>);

impl View {
    fn apply(&mut self, updates: &[ViewUpdate]) {
        for u in updates {
            match u {
                ViewUpdate::ChunkLoad(c) | ViewUpdate::LightUpdate(c) => {
                    self.0.insert(c.pos, Arc::clone(c));
                }
                ViewUpdate::ChunkUnload(p) => {
                    self.0.remove(p);
                }
                _ => {}
            }
        }
    }

    fn at(&self, pos: BlockPos) -> &Chunk {
        self.0.get(&pos.chunk()).expect("chunk shown")
    }
}

/// Checks that every chunk the client shows has the light the engine computes for the same
/// blocks (the chunks the game has loaded).
fn assert_view_matches_reference(g: &Game, view: &View) {
    let chunks: Vec<Chunk> = view
        .0
        .keys()
        .map(|p| (**g.chunks.get(*p).expect("loaded")).clone())
        .collect();
    let expected = reference(chunks);
    for (pos, shown) in &view.0 {
        assert!(
            same_light(shown, &expected[pos]),
            "light of chunk {pos:?} differs from the engine's"
        );
    }
}

/// The flat world with glowstone next to chunk borders and a stone roof over chunk 0, 0.
struct LitGen;

impl ChunkGenerator for LitGen {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = FlatGenerator.generate(pos);
        if (pos.x + pos.z).rem_euclid(2) == 0 {
            chunk.set_block(15, -58, 8, glowstone());
            chunk.set_block(3, -59, 0, glowstone());
        }
        if pos == cp(0, 0) {
            for x in 0..16 {
                for z in 0..16 {
                    chunk.set_block(x, -50, z, stone());
                }
            }
        }
        chunk
    }
    fn sea_level(&self) -> i32 {
        FlatGenerator.sea_level()
    }
    fn is_flat(&self) -> bool {
        true
    }
}

fn lit_game() -> Game {
    game_with(
        config(4, 4),
        Arc::new(LitGen),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    )
}

#[test]
fn chunks_are_stitched_the_same_whatever_order_they_arrive_in() {
    let square: Vec<ChunkPos> = (-1..=1)
        .flat_map(|x| (-1..=1).map(move |z| cp(x, z)))
        .collect();
    let expected = reference(square.iter().map(|p| LitGen.generate(*p)).collect());
    let mut reversed = square.clone();
    reversed.reverse();
    let scrambled: Vec<ChunkPos> = [4, 0, 8, 2, 6, 1, 7, 3, 5]
        .iter()
        .map(|i| square[*i])
        .collect();
    for order in [square.clone(), reversed, scrambled] {
        let mut g = lit_game();
        for pos in &order {
            // A blocking lookup loads exactly this chunk and stitches it to the loaded ones.
            CoreApi::block(&mut g, BlockPos::new(pos.x * 16, 0, pos.z * 16));
        }
        for pos in &square {
            let got = g.chunks.get(*pos).expect("loaded");
            assert!(
                same_light(got, &expected[pos]),
                "chunk {pos:?} after the order {order:?}"
            );
        }
        // Light really crossed a border: under the roof of chunk 0, 0 sky light comes in from
        // the side, and glowstone at x = 15 lights the neighbour.
        let roofed = g.chunks.get(cp(0, 0)).unwrap();
        let edge = sky_light(roofed, BlockPos::new(0, -52, 8));
        assert!(
            edge > 0 && edge < 15,
            "sky light under the roof edge: {edge}"
        );
        let east = g.chunks.get(cp(1, 0)).unwrap();
        assert_eq!(block_light(east, BlockPos::new(16, -58, 8)), 14);
    }
}

#[test]
fn what_a_player_is_shown_matches_the_engine_whatever_the_arrival_order() {
    for _ in 0..3 {
        let mut g = lit_game();
        let mut a = join(&mut g, "alice", 2);
        a.send(ClientAction::Loaded);
        settle(&mut g);
        let mut view = View::default();
        view.apply(&a.drain());
        assert_eq!(view.0.len(), 25);
        assert_view_matches_reference(&g, &view);
    }
}

#[test]
fn a_stored_chunk_without_light_is_lit_on_load() {
    let storage = MemStorage::default();
    let lamp = BlockPos::new(5, -60, 5);
    let mut stored = FlatGenerator.generate(cp(0, 0));
    stored.set_block(5, -60, 5, glowstone());
    // A roof, so sky light is not just the per-column value either.
    for x in 0..8 {
        for z in 0..8 {
            stored.set_block(x, -40, z, stone());
        }
    }
    wipe_light(&mut stored);
    storage.inner.lock().unwrap().chunks.insert((0, 0), stored);
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(storage),
        Box::new(NullStateStorage),
    );
    let mut a = join(&mut g, "alice", 2);
    a.send(ClientAction::Loaded);
    settle(&mut g);
    let mut view = View::default();
    view.apply(&a.drain());
    let shown = view.at(lamp);
    assert_eq!(block_light(shown, lamp), 15);
    assert_eq!(block_light(shown, BlockPos::new(6, -60, 5)), 14);
    assert_eq!(block_light(shown, BlockPos::new(5, -60, 9)), 11);
    assert_eq!(sky_light(shown, BlockPos::new(12, -45, 12)), 15);
    let under = sky_light(shown, BlockPos::new(3, -41, 3));
    assert!(
        under > 0 && under < 15,
        "diffuse light under the roof: {under}"
    );
    assert_view_matches_reference(&g, &view);
}

#[test]
fn placing_and_removing_a_light_source_updates_block_light() {
    let mut g = game_with(
        CoreConfig {
            default_game_mode: GameMode::Creative,
            ..config(4, 4)
        },
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let mut a = loaded(&mut g, "alice", 2);
    let mut view = View(
        player(&g, &a)
            .sent_chunks
            .iter()
            .map(|p| (*p, Arc::clone(g.chunks.get(*p).unwrap())))
            .collect(),
    );
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:glowstone"), 1)),
    );
    let lamp = BlockPos::new(3, -60, 0);
    a.send(ClientAction::UseItemOn {
        hand: Hand::Main,
        pos: BlockPos::new(3, -61, 0),
        face: Face::Up,
        cursor: [0.5, 1.0, 0.5],
    });
    step(&mut g);
    let updates = a.drain();
    assert_eq!(block_changes(&updates), vec![(lamp, glowstone())]);
    assert_light_updates(&updates, &[cp(0, 0), cp(-1, 0), cp(0, -1)]);
    view.apply(&updates);
    assert_eq!(block_light(view.at(lamp), lamp), 15);
    assert_eq!(block_light(view.at(lamp), BlockPos::new(3, -60, 4)), 11);

    a.send(ClientAction::DigStart {
        pos: lamp,
        face: Face::Up,
    });
    step(&mut g);
    let updates = a.drain();
    assert_eq!(block_changes(&updates), vec![(lamp, BlockState::AIR)]);
    assert_light_updates(&updates, &[cp(0, 0), cp(-1, 0), cp(0, -1)]);
    view.apply(&updates);
    assert_eq!(block_light(view.at(lamp), lamp), 0);
    assert_eq!(block_light(view.at(lamp), BlockPos::new(3, -60, 4)), 0);
    assert_view_matches_reference(&g, &view);
}

#[test]
fn opening_a_hole_in_a_roof_lets_sky_light_in() {
    let mut g = game(4, 4);
    let mut a = loaded(&mut g, "alice", 2);
    for x in 4..=12 {
        for z in 4..=12 {
            assert!(CoreApi::set_block(
                &mut g,
                BlockPos::new(x, -55, z),
                stone()
            ));
        }
    }
    step(&mut g);
    let mut view = View(
        player(&g, &a)
            .sent_chunks
            .iter()
            .map(|p| (*p, Arc::clone(g.chunks.get(*p).unwrap())))
            .collect(),
    );
    a.drain();
    let below = BlockPos::new(8, -58, 8);
    let shaded = sky_light(view.at(below), below);
    assert!(shaded < 15, "shaded under the roof: {shaded}");
    assert!(CoreApi::set_block(
        &mut g,
        BlockPos::new(8, -55, 8),
        BlockState::AIR
    ));
    step(&mut g);
    let updates = a.drain();
    assert_light_updates(&updates, &[cp(0, 0)]);
    view.apply(&updates);
    assert_eq!(
        sky_light(view.at(below), below),
        15,
        "sky light falls through"
    );
    assert_eq!(
        sky_light(view.at(below), BlockPos::new(8, -61, 8)),
        0,
        "not into grass"
    );
    assert_view_matches_reference(&g, &view);
}

#[test]
fn light_updates_come_once_per_chunk_and_tick_after_the_block_changes_and_only_to_viewers() {
    let mut g = game_with(
        CoreConfig {
            default_game_mode: GameMode::Creative,
            ..config(4, 4)
        },
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let mut a = loaded(&mut g, "alice", 2);
    let mut b = loaded(&mut g, "bob", 2);
    let mut far = loaded(&mut g, "far", 2);
    far.walk_to(0.5, 1000.5);
    a.walk_to(0.5, 12.5);
    settle(&mut g);
    a.drain();
    b.drain();
    far.drain();
    give(
        &mut g,
        &a,
        Slot::Inventory(0),
        Some(ItemStack::new(item_id("minecraft:glowstone"), 64)),
    );
    // Three lamps in one tick: two inside chunk 0, 0, one on its border with chunk 1, 0.
    for x in [10, 13, 15] {
        a.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos: BlockPos::new(x, -61, 2),
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        });
    }
    step(&mut g);
    for c in [&mut a, &mut b] {
        let updates = c.drain();
        assert_eq!(block_changes(&updates).len(), 3);
        assert_light_updates(&updates, &[cp(0, 0), cp(1, 0)]);
        let viewed = &player(&g, c).sent_chunks;
        assert!(light_updates(&updates).iter().all(|p| viewed.contains(p)));
        let last_change = updates
            .iter()
            .rposition(|u| matches!(u, ViewUpdate::BlockChange { .. }))
            .unwrap();
        let first_light = updates
            .iter()
            .position(|u| matches!(u, ViewUpdate::LightUpdate(_)))
            .unwrap();
        assert!(first_light > last_change, "light after the block changes");
        let mut view = View::default();
        view.apply(&updates);
        let lit = view.at(BlockPos::new(16, -60, 2));
        assert_eq!(block_light(lit, BlockPos::new(16, -60, 2)), 14);
    }
    let far_updates = far.drain();
    assert!(light_updates(&far_updates).is_empty(), "not a viewer");
    assert!(block_changes(&far_updates).is_empty());
    // Nothing more the next tick.
    step(&mut g);
    assert!(light_updates(&a.drain()).is_empty());
}

#[test]
fn a_neighbour_arriving_later_updates_the_light_of_a_chunk_already_sent() {
    let storage = MemStorage::default();
    // Chunk 3, 0 has glowstone on its western border.
    let mut stored = FlatGenerator.generate(cp(3, 0));
    stored.set_block(0, -60, 8, glowstone());
    storage.inner.lock().unwrap().chunks.insert((3, 0), stored);
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(storage),
        Box::new(NullStateStorage),
    );
    let mut a = loaded(&mut g, "alice", 2);
    let border = BlockPos::new(47, -60, 8);
    assert_eq!(block_light(g.chunks.get(cp(2, 0)).unwrap(), border), 0);
    assert!(!g.chunks.is_loaded(cp(3, 0)));
    // Moving one chunk east brings chunk 3, 0 into view.
    a.walk_to(0.5, 16.5);
    settle(&mut g);
    let updates = a.drain();
    assert!(chunk_loads(&updates).contains(&cp(3, 0)));
    assert!(!chunk_loads(&updates).contains(&cp(2, 0)), "not sent again");
    assert!(light_updates(&updates).contains(&cp(2, 0)));
    let mut view = View::default();
    view.apply(&updates);
    assert_eq!(block_light(view.at(border), border), 14);
}

#[test]
fn unloading_a_discarded_glowstone_clears_a_viewed_neighbour_after_reload() {
    let mut g = game_with(
        config(4, 4),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(NullStateStorage),
    );
    let mut a = loaded(&mut g, "alice", 2);
    let border = BlockPos::new(47, -60, 8);
    let lamp = BlockPos::new(48, -60, 8);
    let read = |g: &Game| block_light(g.chunks.get(border.chunk()).unwrap(), border);
    a.drain();
    assert_eq!(read(&g), 0);
    assert!(g.chunks.ensure(lamp.chunk()));
    g.chunks.set_block(lamp, glowstone()).unwrap();
    g.flush_light_updates();
    assert_eq!(read(&g), 14);
    assert_light_updates(&a.drain(), &[border.chunk()]);
    // An explicit unload without saving discards the temporary emitter. Neither
    // the still-visible column nor a fresh neighbour should retain that light.
    assert!(g.chunks.unload_now(lamp.chunk(), false));
    assert!(g.chunks.ensure(lamp.chunk()));
    assert_eq!(g.chunks.block_at(lamp), Some(BlockState::AIR));
    assert_eq!(read(&g), 0);
    g.flush_light_updates();
    let updates = a.drain();
    assert_light_updates(&updates, &[border.chunk()]);
    assert!(!light_updates(&updates).contains(&lamp.chunk()));
    let mut view = View::default();
    view.apply(&updates);
    assert_eq!(block_light(view.at(border), border), 0);
    assert!(!g.chunks.is_dirty(border.chunk()));

    // A surviving source in the visible chunk must still light the same border.
    g.chunks
        .set_block(BlockPos::new(44, -60, 8), glowstone())
        .unwrap();
    g.chunks.set_block(lamp, glowstone()).unwrap();
    assert_eq!(read(&g), 14);
    assert!(g.chunks.unload_now(lamp.chunk(), false));
    assert_eq!(read(&g), 12);
    assert!(g.chunks.ensure(lamp.chunk()));
    assert_eq!(read(&g), 12);
}

#[test]
fn saved_lamp_relights_its_neighbour_after_anvil_reload_and_restart() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("composter-light-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let boot = || {
        game_with(
            config(4, 4),
            Arc::new(FlatGenerator),
            Box::new(composter_anvil::AnvilStorage::open(&root).unwrap()),
            Box::new(NullStateStorage),
        )
    };
    let border = BlockPos::new(-1, -60, 8);
    let lamp = BlockPos::new(0, -60, 8);
    let read = |g: &Game| block_light(g.chunks.get(border.chunk()).unwrap(), border);
    {
        let mut g = boot();
        assert!(g.chunks.ensure(border.chunk()));
        assert!(g.chunks.ensure(lamp.chunk()));
        g.chunks.set_block(lamp, glowstone()).unwrap();
        assert_eq!(read(&g), 14);
        assert!(g.chunks.unload_now(lamp.chunk(), true));
        assert_eq!(read(&g), 0);
        assert!(g.chunks.ensure(lamp.chunk()));
        assert_eq!(read(&g), 14);
        g.shutdown("restart");
    }
    {
        let mut g = boot();
        assert!(g.chunks.ensure(lamp.chunk()));
        assert!(g.chunks.ensure(border.chunk()));
        assert_eq!(read(&g), 14);
        g.chunks.set_block(lamp, BlockState::AIR).unwrap();
        assert!(g.chunks.unload_now(lamp.chunk(), true));
        g.shutdown("restart");
    }
    {
        let mut g = boot();
        assert!(g.chunks.ensure(border.chunk()));
        assert!(g.chunks.ensure(lamp.chunk()));
        assert_eq!(g.chunks.block_at(lamp), Some(BlockState::AIR));
        assert_eq!(read(&g), 0);
        g.shutdown("stop");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn neighbour_lighting_across_cardinal_and_diagonal_unload_edit_rearrival() {
    let mut g = game(4, 4);
    let corner = BlockPos::new(15, -60, 15);
    let cardinal_x = BlockPos::new(16, -60, 15);
    let cardinal_z = BlockPos::new(15, -60, 16);
    let diagonal = BlockPos::new(16, -60, 16);
    for cpos in [corner.chunk(), cardinal_x.chunk(), cardinal_z.chunk(), diagonal.chunk()] {
        assert!(g.chunks.ensure(cpos));
    }

    // Place a glowstone at (15, -60, 15): cardinal neighbours get 14, diagonal gets 13.
    g.chunks.set_block(corner, glowstone()).unwrap();
    assert_eq!(block_light(g.chunks.get(cardinal_x.chunk()).unwrap(), cardinal_x), 14);
    assert_eq!(block_light(g.chunks.get(cardinal_z.chunk()).unwrap(), cardinal_z), 14);
    assert_eq!(block_light(g.chunks.get(diagonal.chunk()).unwrap(), diagonal), 13);

    // Unload the emitter chunk: all cardinal and diagonal neighbours lose the light.
    assert!(g.chunks.unload_now(corner.chunk(), false));
    assert_eq!(block_light(g.chunks.get(cardinal_x.chunk()).unwrap(), cardinal_x), 0);
    assert_eq!(block_light(g.chunks.get(cardinal_z.chunk()).unwrap(), cardinal_z), 0);
    assert_eq!(block_light(g.chunks.get(diagonal.chunk()).unwrap(), diagonal), 0);

    // Re-load emitter chunk and place glowstone again: all 3 neighbours relight accurately.
    assert!(g.chunks.ensure(corner.chunk()));
    g.chunks.set_block(corner, glowstone()).unwrap();
    assert_eq!(block_light(g.chunks.get(cardinal_x.chunk()).unwrap(), cardinal_x), 14);
    assert_eq!(block_light(g.chunks.get(cardinal_z.chunk()).unwrap(), cardinal_z), 14);
    assert_eq!(block_light(g.chunks.get(diagonal.chunk()).unwrap(), diagonal), 13);
}

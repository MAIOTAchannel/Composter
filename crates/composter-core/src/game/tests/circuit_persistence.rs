use composter_anvil::{AnvilStateStorage, AnvilStorage};
use composter_data::blocks;
use std::path::Path;

use super::*;

fn keep_loaded(g: &mut Game, pos: BlockPos) {
    g.chunks.acquire(pos.chunk());
    assert!(g.chunks.ensure(pos.chunk()));
}

fn pulse(g: &mut Game, pos: BlockPos) {
    let repeater = blocks::state_from_properties(
        "minecraft:repeater",
        &[
            ("facing", "north"),
            ("delay", "4"),
            ("locked", "false"),
            ("powered", "false"),
        ],
    )
    .unwrap();
    g.api_set_block(pos, repeater);
    let input = Face::North.offset(pos);
    g.api_set_block(
        input,
        blocks::default_state("minecraft:redstone_block").unwrap(),
    );
    g.api_set_block(input, BlockState::AIR);
}

fn powered(g: &Game, pos: BlockPos) -> bool {
    blocks::properties(g.block_at(pos).unwrap()).any(|p| p == ("powered", "true"))
}

fn open(path: &Path) -> Game {
    game_with(
        config(1, 2),
        Arc::new(FlatGenerator),
        Box::new(AnvilStorage::open(path).unwrap()),
        Box::new(AnvilStateStorage::open(path, path).unwrap()),
    )
}

#[test]
fn redstone_anvil_restart_preserves_short_pulses_remaining_delay_and_cross_chunk_order() {
    let dir = std::env::temp_dir().join(format!(
        "composter-circuit-restart-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let first = BlockPos::new(34, -60, 4);
    let second = BlockPos::new(2, -60, 4);
    {
        let mut g = open(&dir);
        for pos in [first, second] {
            keep_loaded(&mut g, pos);
            pulse(&mut g, pos);
        }
        step(&mut g);
        // A previously confirmed save must not leave shutdown with an older delay.
        g.chunks.save_all_blocking();
        step(&mut g);
        step(&mut g);
        g.shutdown("restart");
    }
    {
        let mut g = open(&dir);
        // Allocate a new tick before either saved column has loaded. Its order
        // follows the earlier transitions even though this process saw it first.
        let fresh = BlockPos::new(5, -60, 35);
        keep_loaded(&mut g, fresh);
        let lamp = blocks::default_state("minecraft:redstone_lamp").unwrap();
        g.api_set_block(fresh, lamp);
        g.schedule_circuit_tick(fresh, 5);
        for pos in [second, first] {
            keep_loaded(&mut g, pos);
        }
        assert_eq!(
            g.chunks.queued_ticks().collect::<Vec<_>>(),
            [first, second, fresh]
        );
        // Five game ticks remained at shutdown. The fifth reaches the saved deadline.
        for _ in 0..4 {
            step(&mut g);
            assert!(!powered(&g, first) && !powered(&g, second));
        }
        for _ in 0..8 {
            step(&mut g);
            assert!(powered(&g, first) && powered(&g, second));
        }
        step(&mut g);
        assert!(!powered(&g, first) && !powered(&g, second));
        assert_eq!(g.chunks.queued_ticks().len(), 0);
        g.shutdown("done");
    }
    let mut g = open(&dir);
    keep_loaded(&mut g, first);
    assert_eq!(
        g.chunks.queued_ticks().len(),
        0,
        "completed ticks must disappear from Anvil"
    );
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn redstone_evicted_short_pulse_pauses_and_resumes_after_retry() {
    let storage = MemStorage::default();
    let mut g = game_with(
        config(1, 2),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let pos = BlockPos::new(2, -60, 4);
    keep_loaded(&mut g, pos);
    pulse(&mut g, pos);
    g.chunks.release(pos.chunk());
    storage.inner.lock().unwrap().fail_saves = 1;
    for _ in 0..130 {
        step(&mut g);
    }
    assert!(!g.chunks.is_loaded(pos.chunk()));
    assert_eq!(g.chunks.queued_ticks().len(), 0);
    keep_loaded(&mut g, pos);
    assert_eq!(g.chunks.queued_ticks().next(), Some(pos));
    for _ in 0..6 {
        step(&mut g);
        assert!(!powered(&g, pos));
    }
    step(&mut g);
    assert!(powered(&g, pos));
}

#[test]
fn redstone_replacement_while_old_eviction_save_is_in_flight_cancels_the_stored_pulse() {
    let storage = MemStorage::default();
    let mut g = game_with(
        config(1, 2),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let pos = BlockPos::new(2, -60, 4);
    keep_loaded(&mut g, pos);
    pulse(&mut g, pos);
    g.chunks.release(pos.chunk());
    storage.gate.close();
    g.tick();
    // An edit from a still-loaded neighbour can reach the unviewed column while
    // the writer holds its old snapshot. Replacing the repeater cancels the pulse.
    let same_kind = g.block_at(pos).unwrap();
    g.api_set_block(pos, BlockState::AIR);
    g.api_set_block(pos, same_kind);
    storage.gate.open();
    for _ in 0..4 {
        step(&mut g);
    }
    assert!(!g.chunks.is_loaded(pos.chunk()));
    keep_loaded(&mut g, pos);
    assert_eq!(g.chunks.queued_ticks().len(), 0);
    for _ in 0..9 {
        step(&mut g);
        assert!(!powered(&g, pos));
    }
}

const PISTON_BASE: BlockPos = BlockPos::new(6, -50, 6);

fn start_stone_piston(g: &mut Game) {
    keep_loaded(g, PISTON_BASE);
    g.api_set_block(
        PISTON_BASE,
        blocks::state_from_properties("minecraft:piston", &[("facing", "east")]).unwrap(),
    );
    g.api_set_block(
        Face::East.offset(PISTON_BASE),
        blocks::default_state("minecraft:stone").unwrap(),
    );
    g.api_set_block(
        Face::West.offset(PISTON_BASE),
        blocks::default_state("minecraft:redstone_block").unwrap(),
    );
}

fn resumed_item(g: &mut Game, x: f64) -> i32 {
    g.spawn_item_raw(
        Position {
            x,
            y: -49.75,
            z: 6.5,
        },
        stack("minecraft:stone", 1),
        Velocity::default(),
        100,
    )
    .unwrap()
}

#[test]
fn piston_eviction_freezes_progress_during_write_retry_and_resumes_native_push() {
    let storage = MemStorage::default();
    let mut g = game_with(
        config(1, 2),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    start_stone_piston(&mut g);
    let chunk = PISTON_BASE.chunk();
    // An autosave of progress 0 is still writing when the second half-step
    // changes the serialization to 0.5. Only the newer snapshot may evict.
    storage.gate.close();
    g.chunks.save_dirty();
    g.tick();
    g.tick();
    g.chunks.release(chunk);
    g.sweep_chunks();
    storage.inner.lock().unwrap().fail_saves = 1;
    storage.gate.open();
    for _ in 0..130 {
        step(&mut g);
    }
    assert!(!g.chunks.is_loaded(chunk));
    let saved = storage.inner.lock().unwrap().chunks[&(chunk.x, chunk.z)]
        .moving_pistons
        .clone();
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().all(|m| m.step == 1));
    keep_loaded(&mut g, PISTON_BASE);
    // These are the 26.3 native post-reload coordinates after saving at T2.
    let id = resumed_item(&mut g, 9.07);
    step(&mut g);
    assert!((g.items[&id].position.x - 9.135).abs() < 1e-8);
    step(&mut g);
    assert!((g.items[&id].position.x - 9.135).abs() < 1e-8);
    g.chunks.save_all_blocking();
    assert!(
        storage.inner.lock().unwrap().chunks[&(chunk.x, chunk.z)]
            .moving_pistons
            .is_empty()
    );
}

#[test]
fn piston_anvil_restart_replays_saved_previous_half_step_before_settling() {
    let dir = std::env::temp_dir().join(format!(
        "composter-piston-resume-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    {
        let mut g = open(&dir);
        start_stone_piston(&mut g);
        step(&mut g);
        g.shutdown("save after first half-step");
    }
    {
        let mut g = open(&dir);
        keep_loaded(&mut g, PISTON_BASE);
        let dest = Face::East.offset(Face::East.offset(PISTON_BASE));
        assert_eq!(
            blocks::name(g.chunks.block_at(dest).unwrap()),
            Some("minecraft:stone")
        );
        assert_eq!(
            blocks::name(g.block_at(dest).unwrap()),
            Some("minecraft:moving_piston")
        );
        let id = resumed_item(&mut g, 8.56);
        for expected in [8.635, 9.135, 9.135] {
            step(&mut g);
            assert!((g.items[&id].position.x - expected).abs() < 1e-8);
        }
        g.shutdown("save finished stroke");
    }
    let mut g = open(&dir);
    keep_loaded(&mut g, PISTON_BASE);
    assert!(
        g.chunks
            .get(PISTON_BASE.chunk())
            .unwrap()
            .moving_pistons
            .is_empty()
    );
    drop(g);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn piston_anvil_reload_order_preserves_competing_pushes_across_chunk_border() {
    let dir = std::env::temp_dir().join(format!(
        "composter-piston-order-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let east = BlockPos::new(13, -50, 6);
    let west = BlockPos::new(18, -50, 6);
    let measure = |g: &mut Game| {
        let id = resumed_item(g, 16.0);
        step(g);
        assert_eq!(g.items[&id].position.x, 16.);
        step(g);
        g.items[&id].position.x
    };
    let uninterrupted;
    {
        let mut g = open(&dir);
        for (base, direction, face) in [(east, "east", Face::East), (west, "west", Face::West)] {
            keep_loaded(&mut g, base);
            g.api_set_block(
                base,
                blocks::state_from_properties("minecraft:piston", &[("facing", direction)])
                    .unwrap(),
            );
            g.api_set_block(
                face.offset(base),
                blocks::default_state("minecraft:stone").unwrap(),
            );
        }
        let power = blocks::default_state("minecraft:redstone_block").unwrap();
        g.api_set_block(Face::West.offset(east), power);
        g.api_set_block(Face::East.offset(west), power);
        // The strokes start in the block event phase.
        g.run_piston_events();
        g.chunks.save_all_blocking();
        uninterrupted = measure(&mut g);
        assert!(
            uninterrupted > 16.0,
            "the eastward moving block ticks first"
        );
        // Keep the T0 disk snapshot used for comparison.
    }
    {
        let mut g = open(&dir);
        keep_loaded(&mut g, west);
        keep_loaded(&mut g, east);
        assert_eq!(measure(&mut g), uninterrupted);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

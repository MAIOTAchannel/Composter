use super::super::tests::*;
use super::*;

/// A flat world whose surface is dirt: grass blocks are random ticking now, and these tests count sections.
struct Bare;

impl ChunkGenerator for Bare {
    fn generate(&self, pos: ChunkPos) -> Chunk {
        let mut chunk = FlatGenerator.generate(pos);
        chunk.fill_layer(FlatGenerator::SURFACE_Y, BlockState::DIRT);
        chunk
    }

    fn sea_level(&self) -> i32 {
        FlatGenerator.sea_level()
    }

    fn is_flat(&self) -> bool {
        true
    }
}

fn bare_game() -> Game {
    game_with(config(2, 2), Arc::new(Bare), Box::new(NullStorage), Box::new(NullStateStorage))
}
fn state(name: &str, key: &str, value: &str) -> BlockState {
    blocks::state_from_properties(name, &[(key, value)]).unwrap()
}

fn farmland(moisture: &str) -> BlockState {
    state(FARMLAND, "moisture", moisture)
}

fn force_position(g: &mut Game, pos: BlockPos) {
    let desired = ((pos.x as u32 & 15) << 2)
        | ((pos.z as u32 & 15) << 10)
        | (((pos.y - WORLD_MIN_Y) as u32 & 15) << 18);
    g.random_ticks.position_rng = desired.wrapping_sub(1013904223).wrapping_mul(0xAAAA_AAAB);
}

fn force_next_hit(g: &mut Game, pos: BlockPos, crop: &str) {
    force_position(g, pos);
    let bound = g.crop_growth_bound(pos, crop).unwrap();
    g.random_ticks.chance_rng = (0..)
        .find_map(|seed| {
            let mut rng = Rng::new(seed);
            let can_grow =
                (crop != "minecraft:beetroots" || rng.below(3) != 0) && rng.below(bound) == 0;
            can_grow.then(|| Rng::new(seed))
        })
        .unwrap();
}

#[test]
fn each_supported_crop_grows_one_stage_and_stays_mature() {
    let mut g = bare_game();
    let _client = loaded(&mut g, "farmer", 2);
    let pos = BlockPos::new(8, -60, 8);
    g.api_set_block(Face::Down.offset(pos), farmland("0"));
    for (crop, before, after) in [
        ("minecraft:wheat", "6", "7"),
        ("minecraft:carrots", "6", "7"),
        ("minecraft:potatoes", "6", "7"),
        ("minecraft:beetroots", "2", "3"),
    ] {
        g.api_set_block(pos, state(crop, "age", before));
        force_next_hit(&mut g, pos, crop);
        step(&mut g);
        let mature = state(crop, "age", after);
        assert_eq!(g.block_at(pos), Some(mature));
        assert!(!randomly_ticks(mature));
        force_next_hit(&mut g, pos, crop);
        step(&mut g);
        assert_eq!(g.block_at(pos), Some(mature));
    }
}

#[test]
fn crop_light_soil_moisture_and_crowding_match_growth_bounds() {
    let mut g = bare_game();
    let _client = loaded(&mut g, "farmer", 2);
    let pos = BlockPos::new(8, -60, 8);
    let crop = "minecraft:wheat";
    let soil = Face::Down.offset(pos);
    assert_eq!(g.crop_growth_bound(pos, crop), None);
    g.api_set_block(soil, farmland("0"));
    assert_eq!(g.crop_growth_bound(pos, crop), Some(13));
    for dx in -1..=1 {
        for dz in -1..=1 {
            g.api_set_block(offset(soil, dx, 0, dz), farmland("7"));
        }
    }
    assert_eq!(g.crop_growth_bound(pos, crop), Some(3));
    let diagonal = offset(pos, 1, 0, 1);
    g.api_set_block(diagonal, state(crop, "age", "7"));
    assert_eq!(g.crop_growth_bound(pos, crop), Some(6));
    g.api_set_block(diagonal, state("minecraft:carrots", "age", "7"));
    assert_eq!(g.crop_growth_bound(pos, crop), Some(3));
    g.api_set_block(Face::North.offset(pos), state(crop, "age", "7"));
    assert_eq!(g.crop_growth_bound(pos, crop), Some(3));
    g.api_set_block(Face::East.offset(pos), state(crop, "age", "7"));
    assert_eq!(g.crop_growth_bound(pos, crop), Some(6));

    let stone = blocks::default_state("minecraft:stone").unwrap();
    let roof: Vec<_> = (-7..=7)
        .flat_map(|dx| (-7..=7).map(move |dz| (offset(pos, dx, 2, dz), stone)))
        .collect();
    g.apply_block_changes(&roof, ContainerFate::Drop);
    assert_eq!(g.crop_growth_bound(pos, crop), None);
    g.api_set_block(
        Face::Up.offset(pos),
        blocks::default_state("minecraft:glowstone").unwrap(),
    );
    assert_eq!(g.crop_growth_bound(pos, crop), Some(6));
}

#[test]
fn farmland_hydrates_from_waterlogged_blocks_and_dries_without_water() {
    let mut g = bare_game();
    let _client = loaded(&mut g, "farmer", 2);
    let pos = BlockPos::new(8, -61, 8);
    let water = offset(pos, -4, 1, 4);
    g.api_set_block(pos, farmland("0"));
    g.api_set_block(water, state("minecraft:oak_slab", "waterlogged", "true"));
    g.random_tick_block(pos, farmland("0"));
    assert_eq!(g.block_at(pos), Some(farmland("7")));
    g.api_set_block(water, BlockState::AIR);
    for moisture in (1..=7).rev() {
        g.random_tick_block(pos, farmland(&moisture.to_string()));
        assert_eq!(g.block_at(pos), Some(farmland(&(moisture - 1).to_string())));
    }
    let above = Face::Up.offset(pos);
    g.api_set_block(above, state("minecraft:wheat", "age", "0"));
    g.random_tick_block(pos, farmland("0"));
    assert_eq!(g.block_at(pos), Some(farmland("0")));
    g.api_set_block(above, BlockState::AIR);
    g.random_tick_block(pos, farmland("0"));
    assert_eq!(g.block_at(pos), Some(BlockState::DIRT));
    assert!(g.chunks.random_tick_section_batch(None, 1).is_empty());
}

#[test]
fn overlaps_tick_each_section_once_and_bounded_batches_wrap() {
    let mut g = bare_game();
    let _first = loaded(&mut g, "first", 2);
    let _second = loaded(&mut g, "second", 2);
    for y in [-61, -45, -29] {
        g.api_set_block(BlockPos::new(8, y, 8), farmland("7"));
    }
    let batch = g.chunks.random_tick_section_batch(None, 2);
    assert_eq!(batch, [(0, 0, 0), (0, 0, 1)]);
    assert_eq!(
        g.chunks.random_tick_section_batch(batch.last().copied(), 2),
        [(0, 0, 2), (0, 0, 0)]
    );
    let mut expected = RandomTicks::new(0);
    expected.position_rng = g.random_ticks.position_rng;
    for section in 0..3 {
        for _ in 0..3 {
            expected.next_pos((0, 0, section));
        }
    }
    step(&mut g);
    assert_eq!(g.random_ticks.position_rng, expected.position_rng);
}

#[test]
fn clicking_ore_enrolls_it_until_the_first_matching_random_tick() {
    let mut g = bare_game();
    let mut client = loaded(&mut g, "miner", 2);
    let pos = BlockPos::new(3, -60, 0);
    for name in ["minecraft:redstone_ore", "minecraft:deepslate_redstone_ore"] {
        let off = state(name, "lit", "false");
        let on = state(name, "lit", "true");
        g.api_set_block(pos, off);
        assert!(g.chunks.random_tick_section_batch(None, 1).is_empty());
        force_position(&mut g, BlockPos::new(8, -60, 8));
        client.send(ClientAction::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Face::Up,
            cursor: [0.5, 1.0, 0.5],
        });
        step(&mut g);
        assert_eq!(g.block_at(pos), Some(on));
        assert_eq!(g.chunks.random_tick_section_batch(None, 1), [(0, 0, 0)]);
        client.drain();
        force_position(&mut g, pos);
        step(&mut g);
        assert_eq!(g.block_at(pos), Some(off));
        assert!(g.chunks.random_tick_section_batch(None, 1).is_empty());
        assert!(client.drain().iter().any(|u| matches!(u,
            ViewUpdate::BlockChange { pos: changed, state } if *changed == pos && *state == off
        )));
    }
}

#[test]
fn preexisting_anvil_crops_tick_only_with_a_nearby_participant() {
    use composter_anvil::AnvilStorage;
    use std::time::{SystemTime, UNIX_EPOCH};

    let path = std::env::temp_dir().join(format!(
        "composter-random-ticks-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
    ));
    let pos = BlockPos::new(56, -60, 8);
    let crop = "minecraft:wheat";
    let fresh = state(crop, "age", "0");
    let grown = state(crop, "age", "1");
    {
        let mut storage = AnvilStorage::open(&path).unwrap();
        let mut chunk = Chunk::new(pos.chunk(), "minecraft:plains");
        chunk.set_block(8, pos.y - 1, 8, farmland("7"));
        chunk.set_block(8, pos.y, 8, fresh);
        storage.save(&chunk).unwrap();
        storage.flush().unwrap();
    }
    let mut cfg = config(2, 2);
    cfg.simulation_distance = 2;
    let open = || {
        game_with(
            cfg.clone(),
            Arc::new(Bare),
            Box::new(AnvilStorage::open(&path).unwrap()),
            Box::new(NullStateStorage),
        )
    };
    {
        let mut g = open();
        g.chunks.acquire(pos.chunk());
        assert!(g.chunks.ensure(pos.chunk()));
        assert_eq!(g.chunks.random_tick_section_batch(None, 1), [(3, 0, 0)]);
        force_next_hit(&mut g, pos, crop);
        step(&mut g);
        assert_eq!(g.block_at(pos), Some(fresh));
        let client = loaded(&mut g, "farmer", 2);
        force_next_hit(&mut g, pos, crop);
        step(&mut g);
        assert_eq!(g.block_at(pos), Some(fresh));
        let near = crate::session::Position {
            x: 16.5,
            y: -60.0,
            z: 8.5,
        };
        g.players[0].position = near;
        set_mode(&mut g, &client, GameMode::Spectator);
        force_next_hit(&mut g, pos, crop);
        step(&mut g);
        assert_eq!(g.block_at(pos), Some(fresh));
        set_mode(&mut g, &client, GameMode::Survival);
        force_next_hit(&mut g, pos, crop);
        step(&mut g);
        assert_eq!(g.block_at(pos), Some(grown));
        g.shutdown("restart");
    }
    {
        let mut g = open();
        assert!(g.chunks.ensure(pos.chunk()));
        assert_eq!(g.block_at(pos), Some(grown));
    }
    std::fs::remove_dir_all(path).unwrap();
}

/// Scripted extension for the `MoistureChangeEvent` occurrence: records `(kind, nums)`, vetoes on demand.
struct Moisture {
    mask: u32,
    veto: bool,
    seen: Arc<Mutex<Vec<Vec<f64>>>>,
}

impl crate::extension::Extension for Moisture {
    fn on_event(&mut self, _: &mut dyn crate::extension::CoreApi, event: &mut crate::extension::Event) {
        if let crate::extension::Event::Occurrence { kind: "moisture_change", nums, cancelled, .. } = event {
            self.seen.lock().unwrap().push(nums.clone());
            *cancelled = self.veto;
        }
    }

    fn interest(&self) -> u32 {
        self.mask
    }
}

#[test]
fn a_moisture_change_event_is_built_only_on_request_and_a_veto_keeps_the_farmland() {
    let pos = BlockPos::new(8, -61, 8);
    let run = |mask: u32, veto: bool| {
        let mut g = bare_game();
        let seen = Arc::default();
        g.set_extension(Some(Box::new(Moisture { mask, veto, seen: Arc::clone(&seen) })));
        g.start_extension();
        let _client = loaded(&mut g, "farmer", 2);
        g.api_set_block(pos, farmland("3"));
        g.random_tick_block(pos, farmland("3"));
        (g.block_at(pos), seen.lock().unwrap().clone())
    };
    let (state_after, seen) = run(crate::extension::interest::ALL, false);
    assert_eq!(state_after, Some(farmland("2")), "dries by one");
    assert_eq!(seen, vec![vec![0.0, 8.0, -61.0, 8.0, f64::from(farmland("2").0)]]);
    let (state_after, seen) = run(crate::extension::interest::ALL, true);
    assert_eq!(state_after, Some(farmland("3")), "vetoed");
    assert_eq!(seen.len(), 1);
    let (state_after, seen) = run(crate::extension::interest::ALL & !crate::extension::interest::MOISTURE, true);
    assert_eq!(state_after, Some(farmland("2")), "nobody listens: the plain behaviour");
    assert!(seen.is_empty());
}

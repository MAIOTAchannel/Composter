//! The weather cycle, `/weather`, weather notices and lightning.

use composter_world::persist::WeatherState;

use super::*;
use crate::game::weather::{Precipitation, precipitation};
use crate::session::EntityKind;

fn run_cmd(g: &mut Game, c: &Client, line: &str) {
    player_mut(g, c).spam = 0;
    c.send(ClientAction::Command(line.to_string()));
    step(g);
}

fn weather_updates(updates: &[ViewUpdate]) -> Vec<(bool, f32, f32)> {
    updates
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Weather {
                raining,
                rain_level,
                thunder_level,
            } => Some((*raining, *rain_level, *thunder_level)),
            _ => None,
        })
        .collect()
}

fn state(g: &Game) -> WeatherState {
    g.world.weather.state
}

#[test]
fn clear_weather_counts_down_and_forces_clear_skies() {
    let mut g = game(2, 2);
    g.set_weather(3, 0, true, true);
    g.advance_weather();
    assert_eq!(
        state(&g),
        WeatherState {
            clear_weather_time: 2,
            rain_time: 0,
            thunder_time: 0,
            raining: false,
            thundering: false,
        }
    );
    g.advance_weather();
    g.advance_weather();
    assert_eq!(state(&g).clear_weather_time, 0);
    // Cleared while neither raining nor thundering: the next toggle is armed for one tick.
    assert_eq!((state(&g).rain_time, state(&g).thunder_time), (1, 1));
    g.advance_weather();
    assert!(
        state(&g).raining && state(&g).thundering,
        "the timers fired"
    );
}

#[test]
fn idle_weather_draws_vanilla_delays_and_durations() {
    let mut g = game(2, 2);
    g.advance_weather();
    let s = state(&g);
    assert!((12_000..=180_000).contains(&s.rain_time), "{s:?}");
    assert!((12_000..=180_000).contains(&s.thunder_time), "{s:?}");
    assert!(!s.raining && !s.thundering);

    g.set_weather(0, 1, true, true);
    g.advance_weather();
    // rain_time hit zero: it toggled to the opposite state and keeps counting from zero.
    assert!(!state(&g).raining && !state(&g).thundering);
    g.set_weather(0, 0, true, true);
    g.advance_weather();
    let s = state(&g);
    assert!((12_000..=24_000).contains(&s.rain_time), "{s:?}");
    assert!((3_600..=15_600).contains(&s.thunder_time), "{s:?}");
}

#[test]
fn levels_fade_by_a_hundredth_per_tick_and_viewers_are_told_each_change() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "Rain", 2);
    c.drain();
    g.set_weather(0, 100_000, true, false);
    let mut seen = Vec::new();
    for _ in 0..105 {
        step(&mut g);
        seen.extend(weather_updates(&c.drain()));
    }
    assert_eq!(g.world.weather.rain_level, 1.0);
    assert_eq!(g.world.weather.thunder_level, 0.0);
    assert!(
        (100..=101).contains(&seen.len()),
        "one notice per changing tick"
    );
    assert!(
        seen[..seen.len() - 1]
            .windows(2)
            .all(|w| (w[1].1 - w[0].1 - 0.01).abs() < 1e-5)
    );
    // `raining` flips once the level passes 0.2.
    let first_raining = seen.iter().position(|s| s.0).unwrap();
    assert!((19..=20).contains(&first_raining));
    assert!(seen[first_raining].1 > 0.2 && seen[first_raining - 1].1 <= 0.2);

    g.set_weather(0, 0, false, false);
    g.world.weather.state.rain_time = 100_000;
    g.world.weather.state.thunder_time = 100_000;
    let mut faded = Vec::new();
    for _ in 0..105 {
        step(&mut g);
        faded.extend(weather_updates(&c.drain()));
    }
    assert_eq!(g.world.weather.rain_level, 0.0);
    assert!((100..=101).contains(&faded.len()));
    assert!(faded.iter().take(79).all(|s| s.0));
    assert!(!faded[80].0, "stops raining below 0.2");
}

#[test]
fn joining_during_rain_gets_the_weather_and_clear_skies_get_nothing() {
    let mut g = game(2, 2);
    let mut early = join(&mut g, "Dry", 2);
    assert!(weather_updates(&early.drain()).is_empty());
    g.world.weather = crate::game::weather::Weather::new(
        WeatherState {
            raining: true,
            thundering: true,
            rain_time: 10_000,
            thunder_time: 10_000,
            ..Default::default()
        },
        1,
    );
    let mut late = join(&mut g, "Wet", 2);
    assert_eq!(weather_updates(&late.drain()), vec![(true, 1.0, 1.0)]);
}

#[test]
fn weather_command_sets_the_state_with_vanilla_durations_and_messages() {
    let mut g = game(2, 2);
    let mut op = loaded(&mut g, "Op", 2);
    let name = player(&g, &op).profile.name.clone();
    CoreApi::set_op(&mut g, op.uuid, &name, true);
    op.drain();

    run_cmd(&mut g, &op, "weather rain 30s");
    assert_eq!(messages(&op.drain()), ["Set the weather to rain"]);
    let s = state(&g);
    assert!(s.raining && !s.thundering);
    assert_eq!(
        (s.rain_time, s.thunder_time, s.clear_weather_time),
        (599, 599, 0)
    );

    run_cmd(&mut g, &op, "weather thunder 2d");
    assert_eq!(messages(&op.drain()), ["Set the weather to rain & thunder"]);
    assert!(state(&g).raining && state(&g).thundering);
    assert_eq!(state(&g).rain_time, 47_999);

    run_cmd(&mut g, &op, "weather clear 100");
    assert_eq!(messages(&op.drain()), ["Set the weather to clear"]);
    let s = state(&g);
    assert!(!s.raining && !s.thundering);
    assert_eq!(s.clear_weather_time, 99);

    run_cmd(&mut g, &op, "weather rain");
    op.drain();
    assert!((11_999..=23_999).contains(&state(&g).rain_time));
    run_cmd(&mut g, &op, "weather clear");
    op.drain();
    assert!((11_999..=179_999).contains(&state(&g).clear_weather_time));
    run_cmd(&mut g, &op, "weather thunder");
    op.drain();
    assert!((3_599..=15_599).contains(&state(&g).rain_time));

    run_cmd(&mut g, &op, "weather rain 0");
    assert_eq!(
        messages(&op.drain()),
        ["The tick count must not be less than 1: found 0", "...her rain 0<--[HERE]"]
    );
    run_cmd(&mut g, &op, "weather rain 5x");
    assert_eq!(messages(&op.drain()), ["Invalid unit", "...er rain 5x<--[HERE]"]);
    run_cmd(&mut g, &op, "weather snow");
    assert_eq!(
        messages(&op.drain()),
        ["Incorrect argument for command", "weather snow<--[HERE]"]
    );
}

#[test]
fn weather_command_needs_operator_permission() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "Guest", 2);
    c.drain();
    run_cmd(&mut g, &c, "weather rain");
    assert_eq!(
        messages(&c.drain()),
        ["You do not have permission to use this command"]
    );
    assert!(!state(&g).raining);
}

#[test]
fn weather_is_saved_and_restored() {
    let state_store = MemState::default();
    let mut g = game_with(
        config(2, 2),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state_store.clone()),
    );
    g.set_weather(0, 5_000, true, true);
    g.save_world_data();
    step(&mut g);
    assert!(g.chunks.wait_idle());
    // A world save reports no completion, so `wait_idle` cannot see it: wait for the write.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let saved = loop {
        if let Some(world) = state_store.inner.lock().unwrap().world.clone() {
            break world.weather;
        }
        assert!(std::time::Instant::now() < deadline, "the world data is written");
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    assert_eq!(
        saved,
        WeatherState {
            clear_weather_time: 0,
            rain_time: 5_000,
            thunder_time: 5_000,
            raining: true,
            thundering: true,
        }
    );
    drop(g);
    let g = game_with(
        config(2, 2),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(state_store),
    );
    assert_eq!(state(&g), saved);
    assert_eq!(
        (g.world.weather.rain_level, g.world.weather.thunder_level),
        (1.0, 1.0),
        "a stored storm starts at full strength"
    );
}

#[test]
fn biomes_decide_between_rain_snow_and_nothing() {
    assert_eq!(precipitation("minecraft:plains"), Precipitation::Rain);
    assert_eq!(precipitation("minecraft:desert"), Precipitation::None);
    assert_eq!(precipitation("minecraft:snowy_plains"), Precipitation::Snow);
}

#[test]
fn lightning_strikes_exposed_ground_during_a_thunderstorm_and_clients_see_it() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "Watcher", 2);
    c.drain();
    // No storm: no strike.
    let chunk = player(&g, &c).position.chunk();
    g.strike_in_chunk(chunk);
    assert!(g.lightning.is_empty());

    g.set_weather(0, 100_000, true, true);
    g.world.weather = crate::game::weather::Weather::new(g.world.weather.state, 1);
    g.strike_in_chunk(chunk);
    assert_eq!(g.lightning.len(), 1);
    step(&mut g);
    let updates = c.drain();
    let bolt = updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::EntitySpawn(s) if s.kind == EntityKind::Lightning => Some(s.entity_id),
            _ => None,
        })
        .expect("a lightning bolt spawned");
    for _ in 0..40 {
        step(&mut g);
    }
    assert!(g.lightning.is_empty(), "the bolt wears out");
    assert!(despawned(&c.drain()).contains(&bolt));
}

#[test]
fn rain_fills_an_open_cauldron_step_by_step_but_not_a_covered_one() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "Watcher", 2);
    g.set_weather(0, 100_000, true, false);
    g.world.weather = crate::game::weather::Weather::new(g.world.weather.state, 7);
    let open = BlockPos::new(3, -60, 3);
    let covered = BlockPos::new(9, -60, 9);
    let empty = composter_data::blocks::state_from_properties("minecraft:cauldron", &[]).unwrap();
    let roof = composter_data::blocks::state_from_properties("minecraft:stone", &[]).unwrap();
    g.apply_block_changes(
        &[
            (open, empty),
            (covered, empty),
            (BlockPos::new(9, -59, 9), roof),
        ],
        crate::game::blocks::ContainerFate::Discard,
    );
    let chunk = player(&g, &c).position.chunk();
    for _ in 0..200_000 {
        g.precipitate_in_chunk(chunk);
    }
    let name = |g: &Game, pos| composter_data::blocks::name(g.block_at(pos).unwrap()).unwrap();
    assert_eq!(name(&g, open), "minecraft:water_cauldron");
    let level = composter_data::blocks::properties(g.block_at(open).unwrap())
        .find(|(k, _)| *k == "level")
        .map(|(_, v)| v.to_owned());
    assert_eq!(level.as_deref(), Some("3"), "filled to the brim");
    assert_eq!(name(&g, covered), "minecraft:cauldron");
}

/// Turns every biome of the chunk into `biome`.
fn set_biome(g: &mut Game, chunk: ChunkPos, biome: &str) {
    let chunk = g.chunks.edit(chunk).expect("a loaded chunk");
    for section in &mut chunk.sections {
        section.biomes = composter_world::PalettedStorage::new(64, biome.to_owned());
    }
}

#[test]
fn rain_piles_one_snow_layer_in_snowy_biomes_and_water_freezes_without_rain() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "Watcher", 2);
    let chunk = player(&g, &c).position.chunk();
    set_biome(&mut g, chunk, "minecraft:snowy_plains");
    let pond = BlockPos::new(3, -61, 3);
    let water = composter_data::blocks::state_from_properties("minecraft:water", &[]).unwrap();
    g.apply_block_changes(&[(pond, water)], crate::game::blocks::ContainerFate::Discard);
    let name = |g: &Game, pos| composter_data::blocks::name(g.block_at(pos).unwrap()).unwrap();
    // Dry weather: the pond freezes, nothing snows.
    g.set_weather(100_000, 0, false, false);
    g.world.weather = crate::game::weather::Weather::new(g.world.weather.state, 3);
    for _ in 0..20_000 {
        g.precipitate_in_chunk(chunk);
    }
    assert_eq!(name(&g, pond), "minecraft:ice");
    let (x0, z0) = (chunk.x * 16, chunk.z * 16);
    let snowed = |g: &Game| -> Vec<(i32, i32)> {
        (0..16)
            .flat_map(|dx| (0..16).map(move |dz| (dx, dz)))
            .filter(|&(dx, dz)| {
                g.block_at(BlockPos::new(x0 + dx, -60, z0 + dz))
                    .and_then(composter_data::blocks::name)
                    == Some("minecraft:snow")
            })
            .collect()
    };
    assert!(snowed(&g).is_empty(), "no rain, no snow");
    // Rain: snow layers appear (the default accumulation height is 1).
    g.set_weather(0, 100_000, true, false);
    g.world.weather = crate::game::weather::Weather::new(g.world.weather.state, 3);
    for _ in 0..20_000 {
        g.precipitate_in_chunk(chunk);
    }
    let covered = snowed(&g);
    assert!(covered.len() > 100, "{} columns snowed", covered.len());
    let layers = |g: &Game, (dx, dz): (i32, i32)| {
        composter_data::blocks::properties(g.block_at(BlockPos::new(x0 + dx, -60, z0 + dz)).unwrap())
            .find(|(k, _)| *k == "layers")
            .map(|(_, v)| v.to_owned())
    };
    assert!(covered.iter().all(|&c| layers(&g, c).as_deref() == Some("1")));
    // Raising the limit lets the pile grow.
    g.world.rules.set(
        composter_world::gamerules::Rule::MaxSnowAccumulationHeight,
        composter_world::gamerules::RuleValue::Int(3),
    );
    for _ in 0..60_000 {
        g.precipitate_in_chunk(chunk);
    }
    assert!(covered.iter().any(|&c| layers(&g, c).as_deref() == Some("3")));
    assert!(covered.iter().all(|&c| layers(&g, c).as_deref() <= Some("3")));
}

#[test]
fn warm_biomes_get_neither_ice_nor_snow() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "Watcher", 2);
    let chunk = player(&g, &c).position.chunk();
    let pond = BlockPos::new(3, -61, 3);
    let water = composter_data::blocks::state_from_properties("minecraft:water", &[]).unwrap();
    g.apply_block_changes(&[(pond, water)], crate::game::blocks::ContainerFate::Discard);
    g.set_weather(0, 100_000, true, false);
    g.world.weather = crate::game::weather::Weather::new(g.world.weather.state, 3);
    for _ in 0..20_000 {
        g.precipitate_in_chunk(chunk);
    }
    assert_eq!(composter_data::blocks::name(g.block_at(pond).unwrap()), Some("minecraft:water"));
    assert_eq!(
        composter_data::blocks::name(g.block_at(BlockPos::new(4, -60, 4)).unwrap()),
        Some("minecraft:air")
    );
}

#[test]
fn desert_and_dry_air_attract_no_lightning() {
    let mut g = game(2, 2);
    let c = loaded(&mut g, "Watcher", 2);
    let chunk = player(&g, &c).position.chunk();
    g.set_weather(0, 100_000, false, false);
    g.strike_in_chunk(chunk);
    assert!(g.lightning.is_empty());
}

//! Worlds created at runtime (`Server.createWorld` / `unloadWorld`).

use composter_data::blocks;
use composter_world::gamerules::Rule;
use composter_world::{Dimension, Rotation};

use super::*;
use crate::extension::CoreApi;
use crate::session::{Position, ViewUpdate};
use crate::worlds::{WorldBackend, WorldFactory, WorldSpec};

fn stone() -> BlockState {
    blocks::default_state("minecraft:stone").unwrap()
}

/// Opens every world on the same in-memory state, so that a world created again finds what
/// was saved.
struct MemFactory(MemState);

impl WorldFactory for MemFactory {
    fn open(&mut self, spec: &WorldSpec) -> Result<WorldBackend, String> {
        let mut state = self.0.clone();
        let data = state.load_world().map_err(|e| e.to_string())?;
        Ok(WorldBackend {
            generator: crate::worlds::default_generator(spec.environment),
            storage: Box::new(NullStorage),
            state: Box::new(state),
            data,
        })
    }
}

fn at(x: f64, y: f64, z: f64) -> Position {
    Position { x, y, z }
}

#[test]
fn a_created_world_is_a_dimension_of_its_own_with_its_environment_type() {
    let mut g = game(2, 2);
    let d = g
        .create_world(WorldSpec::named("Worlds_A", Dimension::Nether, 42))
        .unwrap();
    assert!(d.is_custom());
    assert_eq!(d.key(), "minecraft:worlds_a");
    assert_eq!(d.environment(), Dimension::Nether);
    assert!(g.has_world(d));
    assert_eq!(g.world_dims().last(), Some(&d));
    let infos = CoreApi::worlds(&g);
    assert_eq!(infos.len(), 4);
    assert_eq!(infos[3].name, "Worlds_A");
    assert_eq!(infos[3].seed, 42);
    assert_eq!(infos[3].environment, Dimension::Nether);
    // The same world again, a vanilla key, a name already taken.
    assert_eq!(
        g.create_world(WorldSpec::named("worlds_a", Dimension::Nether, 1)),
        Ok(d)
    );
    let mut vanilla = WorldSpec::named("x", Dimension::Overworld, 0);
    vanilla.key = "minecraft:the_end".into();
    assert_eq!(g.create_world(vanilla), Ok(Dimension::End));
    let mut clash = WorldSpec::named("Worlds_A", Dimension::Overworld, 0);
    clash.key = "minecraft:other_worlds_a".into();
    assert!(g.create_world(clash).is_err());
    assert!(
        g.create_world(WorldSpec::named("Bad Name", Dimension::Overworld, 0))
            .is_err()
    );
    // Blocks are its own: a block set there is not in the overworld.
    let pos = BlockPos::new(3, 40, 3);
    for dim in [d, Dimension::Overworld] {
        g.enter(dim);
        g.chunks.ensure(pos.chunk());
    }
    assert!(g.set_block_in(d, pos, stone()));
    assert_eq!(g.block_in(d, pos), stone());
    assert_ne!(g.block_in(Dimension::Overworld, pos), stone());
    assert_eq!(g.dim, Dimension::Overworld);
    step(&mut g);
}

#[test]
fn time_weather_and_game_rules_are_per_world() {
    let mut g = game(2, 2);
    let d = g
        .create_world(WorldSpec::named("worlds_b", Dimension::Overworld, 7))
        .unwrap();
    g.world.time_of_day = 1000;
    g.world.rules.set_flag(Rule::KeepInventory, false);
    g.enter(d);
    assert_eq!(g.world.time_of_day, 0, "a new world starts at dawn");
    assert_eq!(g.world.seed, 7);
    g.world.time_of_day = 18000;
    g.world.rules.set_flag(Rule::KeepInventory, true);
    g.set_weather(0, 6000, true, false);
    g.enter(Dimension::Overworld);
    assert_eq!(g.world.time_of_day, 1000);
    assert!(!g.world.rules.flag(Rule::KeepInventory));
    assert!(!g.world.weather.state.raining);
    let age = g.world.age;
    step(&mut g);
    // The server's age advances once; each level's clock advances on its own.
    assert_eq!(g.world.age, age + 1);
    assert_eq!(g.world.time_of_day, 1001);
    g.enter(d);
    assert_eq!(g.world.time_of_day, 18001);
    assert!(g.world.rules.flag(Rule::KeepInventory));
    assert!(g.world.weather.state.raining);
    assert_eq!(g.world.age, age + 1);
    g.enter(Dimension::Nether);
    // The vanilla Nether still shares the main level.
    assert_eq!(g.world.time_of_day, 1001);
}

#[test]
fn players_travel_to_a_created_world_and_get_its_time() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "traveller", 2);
    let d = g
        .create_world(WorldSpec::named("worlds_c", Dimension::Overworld, 3))
        .unwrap();
    g.enter(d);
    g.world.time_of_day = 6000;
    g.world.spawn = at(1.5, -60.0, 2.5);
    g.enter(Dimension::Overworld);
    assert!(g.teleport_dimension(c.uuid, d, at(5.5, -60.0, 5.5), Rotation::default()));
    settle(&mut g);
    assert_eq!(player(&g, &c).dim, d);
    let updates = c.drain();
    let change = updates
        .iter()
        .find_map(|u| match u {
            ViewUpdate::ChangeDimension(ch) => Some(ch.clone()),
            _ => None,
        })
        .expect("dimension change");
    assert_eq!(change.dimension, d);
    assert_eq!(change.spawn, (1, -60, 2));
    assert!(updates.iter().any(|u| matches!(u,
        ViewUpdate::Time { time_of_day, .. } if (6000..6010).contains(time_of_day))));
    // The periodic time update of the main level does not reach the player.
    for _ in 0..25 {
        step(&mut g);
    }
    let times: Vec<u64> = c
        .drain()
        .iter()
        .filter_map(|u| match u {
            ViewUpdate::Time { time_of_day, .. } => Some(*time_of_day),
            _ => None,
        })
        .collect();
    assert!(
        !times.is_empty() && times.iter().all(|t| *t >= 6000),
        "{times:?}"
    );
    // While a player is there the world stays loaded; back home it can go.
    assert!(!g.unload_world(d, false));
    assert!(g.teleport_dimension(
        c.uuid,
        Dimension::Overworld,
        at(0.5, -60.0, 0.5),
        Rotation::default()
    ));
    settle(&mut g);
    assert_eq!(player(&g, &c).dim, Dimension::Overworld);
    assert!(g.unload_world(d, false));
    assert!(!g.has_world(d));
    assert!(!d.is_loaded());
    assert_eq!(CoreApi::worlds(&g).len(), 3);
    // Nothing reaches an unloaded world.
    assert!(!g.teleport_dimension(c.uuid, d, at(0.5, -60.0, 0.5), Rotation::default()));
    assert_eq!(g.enter_dimension(d), None);
    assert_eq!(g.block_in(d, BlockPos::new(0, 0, 0)), BlockState::AIR);
    g.enter(d);
    assert_eq!(g.dim, Dimension::Overworld);
    settle(&mut g);
}

#[test]
fn vanilla_dimensions_cannot_be_unloaded() {
    let mut g = game(2, 2);
    for d in Dimension::ALL {
        assert!(!g.unload_world(d, true));
    }
}

#[test]
fn a_saved_world_keeps_its_level_data_when_created_again() {
    let mut g = game(2, 2);
    let mem = MemState::default();
    g.set_world_factory(Box::new(MemFactory(mem.clone())));
    let d = g
        .create_world(WorldSpec::named("worlds_d", Dimension::Overworld, 99))
        .unwrap();
    g.enter(d);
    g.world.time_of_day = 4321;
    g.world.rules.set_flag(Rule::AdvanceTime, false);
    g.enter(Dimension::Overworld);
    g.set_border_size(d, 100.0, 0);
    assert!(g.unload_world(d, true));
    let saved = mem
        .inner
        .lock()
        .unwrap()
        .world
        .clone()
        .expect("level.dat written");
    assert_eq!((saved.seed, saved.time_of_day), (99, 4321));
    // Created again with another seed: the stored level wins (CraftBukkit).
    let again = g
        .create_world(WorldSpec::named("worlds_d", Dimension::Overworld, 1))
        .unwrap();
    assert_eq!(again, d);
    g.enter(d);
    assert_eq!(g.world.seed, 99);
    assert_eq!(g.world.time_of_day, 4321);
    assert!(!g.world.rules.flag(Rule::AdvanceTime));
    g.enter(Dimension::Overworld);
    assert_eq!(g.border_of(d).size(), 100.0);
    // An autosave writes it too.
    g.world.time_of_day = 5;
    g.save_custom_levels();
    assert_eq!(
        mem.inner
            .lock()
            .unwrap()
            .world
            .as_ref()
            .unwrap()
            .time_of_day,
        4321
    );
}

#[test]
fn a_player_saved_in_a_world_that_is_not_loaded_joins_at_the_main_spawn() {
    let mem = MemState::default();
    let uuid = fresh_uuid();
    let gone = Dimension::from_key_or_reserve("minecraft:worlds_never_loaded").unwrap();
    {
        let mut g = game_with(
            config(2, 2),
            Arc::new(FlatGenerator),
            Box::new(NullStorage),
            Box::new(mem.clone()),
        );
        let c = loaded_as(&mut g, "lost", uuid, 2);
        player_mut(&mut g, &c).position = at(500.5, 80.0, 500.5);
        g.save_player(index_of(&g, &c));
    }
    {
        let mut inner = mem.inner.lock().unwrap();
        inner.players.get_mut(&uuid).unwrap().dimension = gone;
    }
    let mut g = game_with(
        config(2, 2),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(mem.clone()),
    );
    let c = loaded_as(&mut g, "lost", uuid, 2);
    let p = player(&g, &c);
    assert_eq!(p.dim, Dimension::Overworld);
    assert!(
        (p.position.x - g.world.spawn.x).abs() < 1.0,
        "{:?}",
        p.position
    );
}

#[test]
fn saving_while_a_created_world_is_active_keeps_the_levels_apart() {
    let main = MemState::default();
    let mut g = game_with(
        config(2, 2),
        Arc::new(FlatGenerator),
        Box::new(NullStorage),
        Box::new(main.clone()),
    );
    let own = MemState::default();
    g.set_world_factory(Box::new(MemFactory(own.clone())));
    let d = g
        .create_world(WorldSpec::named("worlds_e", Dimension::Overworld, 11))
        .unwrap();
    g.world.time_of_day = 100;
    g.enter(d);
    g.world.time_of_day = 777;
    // What `/difficulty`, `/gamerule` or a plugin call does while the world is active.
    g.save_world_data();
    assert_eq!(g.dim, d);
    assert_eq!(g.world.time_of_day, 777);
    g.enter(Dimension::Overworld);
    // The main level is written by the I/O thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let main_saved = loop {
        let saved = main.inner.lock().unwrap().world.clone();
        match saved {
            Some(w) if w.time_of_day == 100 => break w,
            _ if std::time::Instant::now() > deadline => panic!("main level not saved: {saved:?}"),
            _ => std::thread::sleep(std::time::Duration::from_millis(10)),
        }
    };
    assert_eq!(
        (main_saved.time_of_day, main_saved.seed),
        (100, g.world.seed)
    );
    let own_saved = own
        .inner
        .lock()
        .unwrap()
        .world
        .clone()
        .expect("world level saved");
    assert_eq!((own_saved.time_of_day, own_saved.seed), (777, 11));
}

#[test]
fn weather_events_identify_the_created_world_and_veto_flags_independently() {
    let (mut g, log) = scripted(|api, event| match event {
        Event::WeatherChange { dimension, raining, cancelled } => {
            assert_eq!(dimension.key(), "minecraft:weather_events");
            assert_ne!(api.weather().raining, *raining);
            *cancelled = !*raining;
        }
        Event::ThunderChange { dimension, thundering, cancelled } => {
            assert_eq!(dimension.key(), "minecraft:weather_events");
            assert_ne!(api.weather().thundering, *thundering);
            *cancelled = *thundering;
        }
        _ => {}
    });
    let d = g.create_world(WorldSpec::named("weather_events", Dimension::Overworld, 42)).unwrap();
    g.enter(d);
    g.set_weather(0, 1, true, true);
    assert!(g.world.weather.state.raining);
    assert!(!g.world.weather.state.thundering);
    g.advance_weather();
    assert!(g.world.weather.state.raining);
    assert_eq!(g.world.weather.state.rain_time, 1);
    assert_eq!(count(&log, "weather_change"), 2);
    assert_eq!(count(&log, "thunder_change"), 1);
    g.enter(Dimension::Overworld);
    assert!(!g.world.weather.state.raining);
    assert!(!g.world.weather.state.thundering);
}

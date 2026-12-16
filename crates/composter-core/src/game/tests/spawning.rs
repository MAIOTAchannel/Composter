//! Natural spawning, despawning and the behaviours of the species added with it.

use composter_data::spawns::Category;

use super::*;
use crate::game::mobs::spawning::{Pack, SpawnState, global_cap, is_slime_chunk, pick_spawn};
use crate::game::rng::Rng;
use crate::session::Rotation;

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn water() -> BlockState {
    composter_data::blocks::default_state("minecraft:water").unwrap()
}

fn stone() -> BlockState {
    composter_data::blocks::default_state("minecraft:stone").unwrap()
}

fn set_night(g: &mut Game) {
    g.world.time_of_day = 18_000;
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    g.spawn_mob(kind(name), position).unwrap()
}

/// Fills a box of blocks (inclusive corners).
fn fill(g: &mut Game, from: (i32, i32, i32), to: (i32, i32, i32), state: BlockState) {
    for x in from.0..=to.0 {
        for y in from.1..=to.1 {
            for z in from.2..=to.2 {
                g.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
}

fn pool(g: &mut Game, x: (i32, i32), z: (i32, i32)) {
    fill(g, (x.0, -62, z.0), (x.1, -60, z.1), water());
}

fn place_player(g: &mut Game, c: &Client, position: Position, rotation: Rotation) {
    let i = index_of(g, c);
    g.players[i].position = position;
    g.players[i].rotation = rotation;
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

// ---- caps, selection, rules ----

#[test]
fn caps_scale_with_the_spawnable_chunks_and_the_local_cap_is_per_player() {
    // 289 chunks (17 x 17) give exactly the per chunk figure of the category.
    assert_eq!(global_cap(Category::Monster, 289), 70);
    assert_eq!(global_cap(Category::Creature, 289), 10);
    assert_eq!(global_cap(Category::Ambient, 289), 15);
    assert_eq!(global_cap(Category::WaterAmbient, 289), 20);
    assert_eq!(global_cap(Category::WaterCreature, 289), 5);
    assert_eq!(global_cap(Category::Monster, 200), 48);
    assert_eq!(global_cap(Category::Creature, 20), 0);

    let mut state = SpawnState::new(289, 2);
    for _ in 0..69 {
        state.add(Category::Monster, &[0]);
    }
    assert!(state.can_spawn_global(Category::Monster));
    assert!(state.can_spawn_local(Category::Monster, &[0]));
    state.add(Category::Monster, &[0]);
    assert!(!state.can_spawn_global(Category::Monster));
    assert!(!state.can_spawn_local(Category::Monster, &[0]));
    // The other player has seen none of them, but a chunk near both is blocked by the first.
    assert!(state.can_spawn_local(Category::Monster, &[1]));
    assert!(!state.can_spawn_local(Category::Monster, &[0, 1]));
    assert!(state.can_spawn_local(Category::Creature, &[0]));
}

#[test]
fn biome_lists_pick_by_weight_among_implemented_species() {
    let mut rng = Rng::new(7);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..4000 {
        let e = pick_spawn("minecraft:plains", Category::Monster, &mut rng).unwrap();
        seen.insert(e.name);
    }
    for expected in [
        "minecraft:zombie",
        "minecraft:spider",
        "minecraft:slime",
        "minecraft:enderman",
        "minecraft:witch",
        "minecraft:creeper",
    ] {
        assert!(seen.contains(expected), "{expected}");
    }
    // Skeletons and zombie villagers have behaviours now (`mobs/behaviors.rs`).
    for expected in ["minecraft:skeleton", "minecraft:zombie_villager"] {
        assert!(seen.contains(expected), "{expected}");
    }
    // The ocean's water creatures: squid, dolphins and nautiluses.
    for _ in 0..200 {
        let e = pick_spawn("minecraft:ocean", Category::WaterCreature, &mut rng).unwrap();
        assert!(
            ["minecraft:squid", "minecraft:dolphin", "minecraft:nautilus"].contains(&e.name),
            "{}",
            e.name
        );
    }
    // A desert spawns husks, a plain biome does not.
    let desert: std::collections::BTreeSet<_> = (0..4000)
        .map(|_| {
            pick_spawn("minecraft:desert", Category::Monster, &mut rng)
                .unwrap()
                .name
        })
        .collect();
    assert!(desert.contains("minecraft:husk"));
    assert!(!seen.contains("minecraft:husk"));
    assert!(pick_spawn("minecraft:nowhere", Category::Monster, &mut rng).is_none());
    assert!(pick_spawn("minecraft:plains", Category::Axolotls, &mut rng).is_none());
}

#[test]
fn slime_chunks_are_about_one_in_ten() {
    let hits = (-40..40)
        .flat_map(|x| (-40..40).map(move |z| ChunkPos { x, z }))
        .filter(|&c| is_slime_chunk(12345, c))
        .count();
    assert!((480..800).contains(&hits), "{hits} of 6400");
}

#[test]
fn light_rules_use_block_and_dimmed_sky_light() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "light", 2);
    let open = BlockPos::new(3, -60, 3);
    assert_eq!(g.raw_light(open), 15);
    set_night(&mut g);
    assert_eq!(g.raw_light(open), 4, "night dims the sky light by 11");

    // A sealed pocket has neither sky nor block light: monsters may always spawn there.
    fill(&mut g, (8, -63, 8), (8, -63, 8), BlockState::AIR);
    assert_eq!(g.raw_light(BlockPos::new(8, -63, 8)), 0);
    for _ in 0..50 {
        assert!(g.spawn_rules("minecraft:zombie", BlockPos::new(8, -63, 8)));
    }
    // A glowstone next to it lights it: no monster spawns, however often it is asked.
    let glow = composter_data::blocks::default_state("minecraft:glowstone").unwrap();
    g.set_block(BlockPos::new(9, -63, 8), glow);
    assert!(g.raw_light(BlockPos::new(8, -63, 8)) > 0);
    for _ in 0..50 {
        assert!(!g.spawn_rules("minecraft:zombie", BlockPos::new(8, -63, 8)));
    }
    // Peaceful difficulty blocks monsters even in the dark pocket.
    g.set_block(BlockPos::new(9, -63, 8), stone());
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    assert!(!g.spawn_rules("minecraft:zombie", BlockPos::new(8, -63, 8)));
}

#[test]
fn animals_need_grass_and_light() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "grass", 2);
    // Standing on the grass of the flat world in daylight.
    assert!(g.spawn_rules("minecraft:cow", BlockPos::new(3, -60, 3)));
    assert!(g.spawn_rules("minecraft:rabbit", BlockPos::new(3, -60, 3)));
    // Not on stone, not in a dark place.
    g.set_block(BlockPos::new(3, -61, 3), stone());
    assert!(!g.spawn_rules("minecraft:cow", BlockPos::new(3, -60, 3)));
    fill(&mut g, (8, -63, 8), (8, -63, 8), BlockState::AIR);
    let dirt = composter_data::blocks::default_state("minecraft:grass_block").unwrap();
    g.set_block(BlockPos::new(8, -64, 8), dirt);
    assert!(!g.spawn_rules("minecraft:cow", BlockPos::new(8, -63, 8)));
}

// ---- the spawner itself ----

#[test]
fn spawning_is_off_unless_enabled() {
    let mut g = game(2, 6);
    let _c = loaded(&mut g, "quiet", 6);
    assert!(!g.rule(composter_world::gamerules::Rule::SpawnMobs));
    set_night(&mut g);
    run(&mut g, 60);
    assert!(g.mobs.is_empty());
}

#[test]
fn animals_spawn_in_packs_far_from_the_player_within_the_cap() {
    let mut g = game(2, 6);
    let c = loaded(&mut g, "farmer", 6);
    g.world
        .rules
        .set_flag(composter_world::gamerules::Rule::SpawnMobs, true);
    g.ticks = 400; // an animal tick
    for _ in 0..200 {
        g.natural_spawning();
    }
    assert!(g.mobs.values().any(|m| !m.is_monster()), "animals spawned");
    let allowed = [
        "minecraft:sheep",
        "minecraft:pig",
        "minecraft:chicken",
        "minecraft:cow",
        "minecraft:horse",
        "minecraft:donkey",
    ];
    let me = player(&g, &c).position;
    let chunks = {
        let mut n = 0;
        for x in -8..=8 {
            for z in -8..=8 {
                if !g.chunks.is_loaded(ChunkPos { x, z }) {
                    continue;
                }
                let centre = Position {
                    x: f64::from(x * 16 + 8),
                    y: 0.0,
                    z: f64::from(z * 16 + 8),
                };
                if (centre.x - me.x).hypot(centre.z - me.z) < 128.0 {
                    n += 1;
                }
            }
        }
        n
    };
    // Slimes may appear in slime chunks even by day (vanilla does too); count animals only.
    let animals = |m: &&crate::game::mobs::Mob| !m.is_monster();
    assert!(
        g.mobs.values().filter(animals).count() as u32
            <= global_cap(Category::Creature, chunks) + 4
    );
    for mob in g.mobs.values().filter(animals) {
        let name = composter_data::entities::name(mob.appearance().kind).unwrap();
        assert!(allowed.contains(&name), "{name}");
        assert!(!mob.persistence_required);
        let d = (mob.position.x - me.x).hypot(mob.position.z - me.z);
        assert!(d > 24.0, "{name} spawned {d} blocks away");
    }
}

#[test]
fn a_spawn_attempt_makes_a_pack_of_the_listed_size() {
    let mut g = game(2, 6);
    let _c = loaded(&mut g, "pack", 6);
    g.world
        .rules
        .set_flag(composter_world::gamerules::Rule::SpawnMobs, true);
    g.ticks = 400;
    // Run attempts on one chunk until something spawned; packs of one species come together.
    let chunk = ChunkPos { x: 4, z: 4 };
    let mut best = 0;
    for _ in 0..400 {
        let mut state = SpawnState::new(2000, 1);
        let before = g.mobs.len();
        let me = [g.players[0].position];
        g.spawn_category_for_chunk(Category::Creature, chunk, &me, &[0], &mut state);
        best = best.max(g.mobs.len() - before);
        if best >= 2 {
            break;
        }
    }
    assert!(
        best >= 2,
        "a pack of at least two animals spawned, best {best}"
    );
    assert!(best <= 4);
}

#[test]
fn monsters_spawn_in_the_dark_but_never_on_peaceful() {
    let mut g = game(2, 6);
    let _c = loaded(&mut g, "night", 6);
    g.world
        .rules
        .set_flag(composter_world::gamerules::Rule::SpawnMobs, true);
    set_night(&mut g);
    g.ticks = 1;
    for _ in 0..300 {
        g.natural_spawning();
    }
    let monsters = g.mobs.values().filter(|m| m.is_monster()).count();
    assert!(monsters > 0, "monsters spawned at night");
    assert!(g.mobs.values().all(|m| !m.persistence_required));

    let mut g = game(2, 6);
    let _c = loaded(&mut g, "calm", 6);
    g.world
        .rules
        .set_flag(composter_world::gamerules::Rule::SpawnMobs, true);
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    set_night(&mut g);
    g.ticks = 1;
    for _ in 0..300 {
        g.natural_spawning();
    }
    assert!(g.mobs.is_empty());
    // And monsters that exist are removed when the difficulty drops to peaceful.
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "peace", 2);
    let spider = spawn(&mut g, "minecraft:spider", at(6.5, 6.5));
    g.world.difficulty = composter_world::Difficulty::Peaceful;
    step(&mut g);
    assert!(!g.mobs.contains_key(&spider));
}

#[test]
fn chunk_generation_spawns_animals_once_per_fresh_chunk() {
    let mut g = game(2, 6);
    let _c = loaded(&mut g, "worldgen", 6);
    assert!(
        !g.chunks.fresh_chunks.is_empty(),
        "the generator produced chunks"
    );
    g.world
        .rules
        .set_flag(composter_world::gamerules::Rule::SpawnMobs, true);
    g.spawn_for_fresh_chunks();
    assert!(g.chunks.fresh_chunks.is_empty());
    assert!(!g.mobs.is_empty());
    for mob in g.mobs.values() {
        assert!(!mob.persistence_required);
        assert_eq!(mob.position.y, -60.0);
    }
}

// ---- despawning ----

#[test]
fn natural_monsters_despawn_far_away_or_when_idle_but_persistent_ones_stay() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "despawn", 2);
    let far = spawn(&mut g, "minecraft:zombie", at(8.5, 0.5));
    let kept = spawn(&mut g, "minecraft:zombie", at(8.5, 4.5));
    let cow = spawn(&mut g, "minecraft:cow", at(8.5, 8.5));
    let idle = spawn(&mut g, "minecraft:zombie", at(9.5, 0.5));
    let near = spawn(&mut g, "minecraft:zombie", at(10.5, 10.5));
    let squid_far = spawn(&mut g, "minecraft:bat", at(11.5, 10.5));
    // Mobs far from the loaded player are placed by moving them after the spawn.
    for (id, x) in [
        (far, 200.0),
        (kept, 200.0),
        (cow, 200.0),
        (idle, 40.5),
        (squid_far, 100.0),
    ] {
        g.mobs.get_mut(&id).unwrap().position.x = x;
    }
    g.mobs.get_mut(&kept).unwrap().persistence_required = true;
    g.mobs.get_mut(&idle).unwrap().no_action_time = 700;
    g.mobs.get_mut(&near).unwrap().no_action_time = 700;
    // `check_despawn` only runs for mobs in loaded chunks, so test the rule directly.
    for id in [far, kept, cow, squid_far] {
        g.mobs.get_mut(&id).unwrap().position.x = 8.5 + 100.0;
    }
    for id in [far, kept, cow] {
        g.mobs.get_mut(&id).unwrap().position.x = 200.0;
    }
    assert!(g.check_despawn(far), "far monsters vanish at once");
    assert!(!g.check_despawn(kept), "persistent mobs stay");
    assert!(!g.check_despawn(cow), "animals never despawn");
    // Bats vanish beyond 128 blocks too.
    g.mobs.get_mut(&squid_far).unwrap().position.x = 200.0;
    assert!(g.check_despawn(squid_far));
    // The idle monster is removed with 1/800 per tick; the close one never is and resets.
    for _ in 0..20_000 {
        if g.mobs.contains_key(&idle) {
            g.mobs.get_mut(&idle).unwrap().no_action_time = 700;
            g.check_despawn(idle);
        }
    }
    assert!(!g.mobs.contains_key(&idle));
    assert!(!g.check_despawn(near));
    assert_eq!(g.mobs[&near].no_action_time, 0);
}

// ---- species ----

#[test]
fn spider_climbs_walls_leaps_and_is_neutral_in_the_light() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "prey", 2);
    place_player(
        &mut g,
        &c,
        Position {
            x: 10.5,
            y: -60.0,
            z: 0.5,
        },
        Rotation::default(),
    );
    fill(&mut g, (7, -60, -3), (7, -57, 4), stone());
    let spider = spawn(&mut g, "minecraft:spider", at(4.5, 0.5));
    g.mobs.get_mut(&spider).unwrap().ai.provoked_until = u64::MAX;
    let mut climbed = false;
    let mut flagged = false;
    for _ in 0..80 {
        step(&mut g);
        let m = &g.mobs[&spider];
        climbed |= m.position.y > -58.9;
        flagged |= m.appearance().climbing;
    }
    assert!(flagged, "the climbing flag is synced");
    assert!(
        climbed,
        "the spider went up the wall, y = {}",
        g.mobs[&spider].position.y
    );

    // A spider in the open at 3 blocks leaps at its target.
    let mut g = game(2, 4);
    let c = loaded(&mut g, "leaped", 2);
    set_night(&mut g);
    place_player(
        &mut g,
        &c,
        Position {
            x: 8.5,
            y: -60.0,
            z: 0.5,
        },
        Rotation::default(),
    );
    let spiders: Vec<_> = (0..12)
        .map(|i| {
            spawn(
                &mut g,
                "minecraft:spider",
                at(5.5, 0.5 + f64::from(i) * 1.5 - 9.0),
            )
        })
        .collect();
    let mut best = 0.0f64;
    for _ in 0..30 {
        step(&mut g);
        for id in &spiders {
            best = best.max(g.mobs[id].position.y + 60.0);
        }
    }
    assert!(best > 0.05, "the spider left the ground, {best}");
}

#[test]
fn spiders_ignore_players_in_bright_light_until_hit() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "bright", 2);
    place_player(
        &mut g,
        &c,
        Position {
            x: 0.5,
            y: -60.0,
            z: 0.5,
        },
        Rotation::default(),
    );
    let spider = spawn(&mut g, "minecraft:spider", at(1.6, 0.5));
    run(&mut g, 30);
    assert_eq!(player(&g, &c).health, 20.0, "daylight: neutral");
    g.mobs.get_mut(&spider).unwrap().ai.provoked_until = g.ticks + 600;
    g.mobs.get_mut(&spider).unwrap().position = at(1.6, 0.5);
    run(&mut g, 10);
    assert!(
        player(&g, &c).health < 20.0,
        "hit spiders attack in daylight"
    );

    let mut g = game(2, 4);
    let c = loaded(&mut g, "dark", 2);
    set_night(&mut g);
    spawn(&mut g, "minecraft:cave_spider", at(1.4, 0.5));
    run(&mut g, 10);
    assert!(player(&g, &c).health < 20.0, "at night spiders attack");
}

#[test]
fn zombies_and_drowned_burn_in_daylight_but_husks_do_not() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "sun", 2);
    g.world.time_of_day = 1000;
    let zombie = spawn(&mut g, "minecraft:zombie", at(8.5, 8.5));
    let drowned = spawn(&mut g, "minecraft:drowned", at(9.5, 8.5));
    let husk = spawn(&mut g, "minecraft:husk", at(10.5, 8.5));
    let mut burned = [false; 3];
    let mut flagged = false;
    for _ in 0..120 {
        step(&mut g);
        for (i, id) in [zombie, drowned, husk].into_iter().enumerate() {
            if let Some(m) = g.mobs.get(&id) {
                burned[i] |= m.ai.fire_ticks > 0;
                flagged |= m.appearance().burning;
            }
        }
    }
    assert!(
        burned[0] && burned[1],
        "zombie and drowned catch fire in the sun"
    );
    assert!(!burned[2], "husks are immune");
    assert!(flagged, "the fire flag is synced");
    let health = |id: i32| g.mobs.get(&id).map_or(0.0, |m| m.appearance().health);
    assert!(health(zombie) < 20.0 && health(drowned) < 20.0);
    assert_eq!(health(husk), 20.0);
}

#[test]
fn shade_and_water_stop_the_burning() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "shade", 2);
    g.world.time_of_day = 1000;
    fill(&mut g, (-2, -57, -2), (14, -57, 14), stone());
    let zombie = spawn(&mut g, "minecraft:zombie", at(8.5, 8.5));
    run(&mut g, 80);
    assert_eq!(g.mobs[&zombie].ai.fire_ticks, 0);
    // In water a burning mob is extinguished.
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "wet", 2);
    g.world.time_of_day = 1000;
    pool(&mut g, (8, 11), (8, 11));
    let zombie = spawn(
        &mut g,
        "minecraft:zombie",
        Position {
            x: 9.5,
            y: -60.5,
            z: 9.5,
        },
    );
    g.mobs.get_mut(&zombie).unwrap().ai.fire_ticks = 100;
    run(&mut g, 3);
    assert_eq!(g.mobs[&zombie].ai.fire_ticks, 0);
}

#[test]
fn drowned_swim_to_a_player_across_a_pool() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "shore", 2);
    place_player(
        &mut g,
        &c,
        Position {
            x: 12.5,
            y: -60.0,
            z: 0.5,
        },
        Rotation::default(),
    );
    pool(&mut g, (2, 9), (-3, 4));
    let drowned = spawn(
        &mut g,
        "minecraft:drowned",
        Position {
            x: 3.5,
            y: -60.5,
            z: 0.5,
        },
    );
    run(&mut g, 60);
    let m = &g.mobs[&drowned];
    assert!(
        m.position.x > 5.5,
        "swam towards the player, x = {}",
        m.position.x
    );
    assert!(m.position.y > -62.0, "stayed afloat, y = {}", m.position.y);
}

#[test]
fn enderman_is_neutral_until_stared_at() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "looker", 2);
    let enderman = spawn(&mut g, "minecraft:enderman", at(4.5, 0.5));
    place_player(
        &mut g,
        &c,
        Position {
            x: 8.5,
            y: -60.0,
            z: 0.5,
        },
        Rotation {
            yaw: -90.0,
            pitch: 0.0,
        },
    );
    run(&mut g, 30);
    assert_eq!(
        g.mobs[&enderman].ai.provoked_until, 0,
        "looking away: no aggro"
    );
    // Looking at it (yaw 90 faces -x; the eyes of both are about level).
    place_player(
        &mut g,
        &c,
        Position {
            x: 8.5,
            y: -60.0,
            z: 0.5,
        },
        Rotation {
            yaw: 90.0,
            pitch: -14.0,
        },
    );
    run(&mut g, 12);
    let angry = g.mobs.get(&enderman).unwrap();
    assert!(angry.ai.provoked_until > g.ticks, "stared at: aggravated");
}

#[test]
fn enderman_in_water_teleports_out_and_takes_damage() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "rain", 2);
    pool(&mut g, (6, 9), (6, 9));
    let enderman = spawn(
        &mut g,
        "minecraft:enderman",
        Position {
            x: 7.5,
            y: -60.5,
            z: 7.5,
        },
    );
    step(&mut g);
    let m = &g.mobs[&enderman];
    assert!(m.appearance().health < 40.0);
    let p = m.position;
    assert!(
        !(6.0..10.0).contains(&p.x) || !(6.0..10.0).contains(&p.z) || p.y > -60.0,
        "left the pool: {p:?}"
    );
}

#[test]
fn teleporting_needs_ground_and_air_and_rejects_water() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "tp", 2);
    pool(&mut g, (6, 9), (6, 9));
    let enderman = spawn(&mut g, "minecraft:enderman", at(2.5, 2.5));
    assert!(
        g.teleport_mob(enderman, 12.3, -50.0, 5.2),
        "falls to the ground"
    );
    let p = g.mobs[&enderman].position;
    assert_eq!((p.x, p.y, p.z), (12.5, -60.0, 5.5));
    assert!(!g.teleport_mob(enderman, 7.0, -50.0, 7.0), "not onto water");
    assert!(
        !g.teleport_mob(enderman, 400.0, -50.0, 400.0),
        "not into unloaded chunks"
    );
    assert_eq!(g.mobs[&enderman].position.x, 12.5);
}

#[test]
fn slime_hops_towards_players_and_hurts_by_size() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "slimed", 2);
    place_player(
        &mut g,
        &c,
        Position {
            x: 6.5,
            y: -60.0,
            z: 0.5,
        },
        Rotation::default(),
    );
    let slime = spawn(&mut g, "minecraft:slime", at(2.5, 0.5));
    g.mobs.get_mut(&slime).unwrap().set_slime_size(1);
    let mut airborne = false;
    for _ in 0..80 {
        step(&mut g);
        airborne |= g.mobs[&slime].position.y > -59.9;
    }
    assert!(airborne, "it hopped");
    assert!(g.mobs[&slime].position.x > 3.5, "towards the player");
    assert_eq!(player(&g, &c).health, 20.0, "tiny slimes do not hurt");

    // A size 2 slime next to the player hurts for 2.
    let mut g = game(2, 4);
    let c = loaded(&mut g, "bitten", 2);
    let slime = spawn(&mut g, "minecraft:slime", at(1.0, 0.5));
    g.mobs.get_mut(&slime).unwrap().set_slime_size(2);
    step(&mut g);
    assert_eq!(player(&g, &c).health, 18.0);
    assert_eq!(g.mobs[&slime].appearance().size, 2);
    assert_eq!(g.mobs[&slime].appearance().health, 4.0);
    assert_eq!(g.mobs[&slime].appearance().max_health, 4.0);
}

#[test]
fn slime_splits_into_smaller_slimes_when_it_dies() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "splitter", 2);
    let big = spawn(&mut g, "minecraft:slime", at(8.5, 8.5));
    g.mobs.get_mut(&big).unwrap().set_slime_size(4);
    g.kill_mob(big, false);
    // Big slimes drop nothing.
    assert!(g.items.is_empty());
    run(&mut g, 25);
    assert!(!g.mobs.contains_key(&big));
    let kids: Vec<_> = g.mobs.values().map(|m| m.appearance()).collect();
    assert!((2..=4).contains(&kids.len()), "{} children", kids.len());
    assert!(kids.iter().all(|k| k.size == 2 && k.health == 4.0));
    // A medium slime splits once more, tiny ones do not and drop slimeballs.
    let medium = *g.mobs.keys().next().unwrap();
    g.kill_mob(medium, false);
    run(&mut g, 25);
    assert!(g.mobs.values().any(|m| m.appearance().size == 1));
    let tiny = g
        .mobs
        .iter()
        .find(|(_, m)| m.appearance().size == 1)
        .map(|(id, _)| *id)
        .unwrap();
    let before = g.mobs.len();
    g.kill_mob(tiny, false);
    run(&mut g, 25);
    assert_eq!(g.mobs.len(), before - 1, "tiny slimes do not split");
}

#[test]
fn slime_spawns_with_a_random_size_and_matching_health() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "sizes", 2);
    let mut sizes = std::collections::BTreeSet::new();
    for i in 0..60 {
        let id = spawn(
            &mut g,
            "minecraft:slime",
            at(8.5 + f64::from(i % 5), 8.5 + f64::from(i / 5)),
        );
        let a = g.mobs[&id].appearance();
        assert!([1, 2, 4].contains(&a.size));
        assert_eq!(a.health, f32::from(a.size) * f32::from(a.size));
        sizes.insert(a.size);
    }
    assert_eq!(sizes.len(), 3);
}

#[test]
fn passive_land_species_wander_without_attacking() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "calm", 2);
    let names = [
        "minecraft:rabbit",
        "minecraft:horse",
        "minecraft:donkey",
        "minecraft:wolf",
        "minecraft:cat",
    ];
    let ids: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, n)| spawn(&mut g, n, at(1.5 + i as f64 * 1.2, 1.5)))
        .collect();
    let start: Vec<_> = ids.iter().map(|id| g.mobs[id].position).collect();
    let mut hopped = false;
    for _ in 0..300 {
        step(&mut g);
        hopped |= g.mobs[&ids[0]].position.y > -59.9;
    }
    assert_eq!(player(&g, &c).health, 20.0);
    let moved = ids
        .iter()
        .zip(&start)
        .filter(|(id, s)| (g.mobs[*id].position.x - s.x).hypot(g.mobs[*id].position.z - s.z) > 0.5)
        .count();
    assert!(moved >= 3, "{moved} of 5 wandered");
    assert!(hopped, "rabbits hop");
    for id in &ids {
        assert!(g.mobs[id].position.y > -61.0, "none fell through the floor");
    }
}

#[test]
fn fish_and_squid_swim_inside_their_pool_and_bats_fly() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "pond", 2);
    pool(&mut g, (2, 9), (3, 10));
    // Stone rims around the water so that the swimmers cannot spill out over the pool's edge.
    fill(&mut g, (1, -60, 2), (10, -60, 2), stone());
    fill(&mut g, (1, -60, 11), (10, -60, 11), stone());
    fill(&mut g, (1, -60, 3), (1, -60, 10), stone());
    fill(&mut g, (10, -60, 3), (10, -60, 10), stone());
    let squid = spawn(
        &mut g,
        "minecraft:squid",
        Position {
            x: 5.5,
            y: -61.5,
            z: 6.5,
        },
    );
    let cod = spawn(
        &mut g,
        "minecraft:cod",
        Position {
            x: 4.5,
            y: -61.5,
            z: 5.5,
        },
    );
    let salmon = spawn(
        &mut g,
        "minecraft:salmon",
        Position {
            x: 6.5,
            y: -61.5,
            z: 8.5,
        },
    );
    let bat = spawn(
        &mut g,
        "minecraft:bat",
        Position {
            x: 8.5,
            y: -55.0,
            z: -6.5,
        },
    );
    let start: Vec<_> = [squid, cod, salmon, bat]
        .iter()
        .map(|id| g.mobs[id].position)
        .collect();
    for _ in 0..200 {
        step(&mut g);
        for id in [squid, cod, salmon] {
            let p = g.mobs[&id].position;
            assert!(
                (2.0..10.0).contains(&p.x) && (3.0..11.0).contains(&p.z) && p.y < -59.0,
                "{id} left the pool: {p:?}"
            );
        }
    }
    for (i, id) in [squid, cod, salmon].into_iter().enumerate() {
        let p = g.mobs[&id].position;
        assert!((p.x - start[i].x).hypot(p.z - start[i].z) > 0.3, "swimming");
    }
    let b = g.mobs[&bat].position;
    assert!(
        b.y > -61.0,
        "the bat did not drop to the ground and stay: {b:?}"
    );
    assert!(
        (b.x - start[3].x).hypot(b.z - start[3].z) > 1.0,
        "the bat flew"
    );
}

#[test]
fn species_loot_and_nothing_else() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "loot", 2);
    for _ in 0..40 {
        for name in [
            "minecraft:spider",
            "minecraft:enderman",
            "minecraft:drowned",
            "minecraft:rabbit",
            "minecraft:squid",
        ] {
            let id = spawn(&mut g, name, at(8.5, 8.5));
            g.kill_mob(id, false);
        }
    }
    fn has(g: &Game, n: &str) -> bool {
        let item = composter_data::items::id(n).unwrap();
        g.items.values().any(|i| i.stack.item == item)
    }
    assert!(has(&g, "minecraft:string"));
    assert!(has(&g, "minecraft:ender_pearl"));
    assert!(has(&g, "minecraft:rotten_flesh"));
    assert!(has(&g, "minecraft:rabbit_hide") || has(&g, "minecraft:rabbit"));
    assert!(has(&g, "minecraft:ink_sac"));
    // A size 2 slime drops nothing, a tiny one may drop slimeballs.
    g.items.clear();
    for _ in 0..30 {
        let id = spawn(&mut g, "minecraft:slime", at(8.5, 8.5));
        g.mobs.get_mut(&id).unwrap().set_slime_size(2);
        g.kill_mob(id, false);
    }
    assert!(g.items.is_empty());
    for _ in 0..30 {
        let id = spawn(&mut g, "minecraft:slime", at(8.5, 8.5));
        g.mobs.get_mut(&id).unwrap().set_slime_size(1);
        g.kill_mob(id, false);
    }
    assert!(has(&g, "minecraft:slime_ball"));
}

#[test]
fn species_state_is_announced_to_viewers() {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "viewer", 2);
    let slime = spawn(&mut g, "minecraft:slime", at(8.5, 8.5));
    g.mobs.get_mut(&slime).unwrap().set_slime_size(4);
    g.mobs.get_mut(&slime).unwrap().synced_appearance = g.mobs[&slime].appearance();
    step(&mut g);
    let spawn_state = c
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::EntitySpawn(s) => match s.kind {
                EntityKind::Mob(m) if s.entity_id == slime => Some(m),
                _ => None,
            },
            _ => None,
        })
        .unwrap();
    assert_eq!(spawn_state.size, 4);
    assert_eq!(spawn_state.max_health, 16.0);
    assert!(!spawn_state.burning && !spawn_state.climbing);
}

#[test]
fn new_species_and_slime_sizes_survive_a_chunk_unload() {
    let storage = MemStorage::default();
    let mut g = game_with(
        config(2, 2),
        Arc::new(FlatGenerator),
        Box::new(storage.clone()),
        Box::new(NullStateStorage),
    );
    let a = loaded(&mut g, "keeper", 2);
    let slime = spawn(&mut g, "minecraft:slime", at(8.5, 8.5));
    g.mobs.get_mut(&slime).unwrap().set_slime_size(4);
    assert!(g.hurt_mob(slime, at(0.0, 0.0), 7.0));
    let slime_uuid = g.mobs[&slime].uuid;
    let spider = spawn(&mut g, "minecraft:spider", at(9.5, 8.5));
    let spider_uuid = g.mobs[&spider].uuid;
    g.mobs.get_mut(&spider).unwrap().persistence_required = true;
    a.send(ClientAction::Disconnected);
    for _ in 0..40 {
        step(&mut g);
        if g.chunks.len() == 0 {
            break;
        }
    }
    assert!(g.mobs.is_empty(), "stashed with the chunk");
    let _b = loaded(&mut g, "returner", 2);
    let find = |uuid: Uuid| g.mobs.values().find(|m| m.uuid == uuid).unwrap();
    let slime = find(slime_uuid);
    assert_eq!(slime.appearance().size, 4);
    assert_eq!(slime.appearance().health, 9.0);
    assert_eq!(slime.appearance().max_health, 16.0);
    let spider = find(spider_uuid);
    assert!(spider.persistence_required);
    assert_eq!(spider.appearance().kind, kind("minecraft:spider"));
}

#[test]
fn natural_packs_roll_babies_like_finalize_spawn() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "packs", 2);
    // Animals: the first of a pack is an adult, later ones are babies about 5 % of the time.
    let (mut babies, mut later) = (0, 0);
    for _ in 0..400 {
        let mut pack = Pack::default();
        for member in 0..4 {
            let id = spawn(&mut g, "minecraft:cow", at(8.5, 8.5));
            g.finalize_natural(id, &mut pack);
            let baby = g.mobs[&id].appearance().baby;
            if member == 0 {
                assert!(!baby, "the first of a pack is an adult");
            } else {
                later += 1;
                babies += usize::from(baby);
            }
            g.mobs.remove(&id);
        }
    }
    let rate = babies as f64 / later as f64;
    assert!((0.02..0.09).contains(&rate), "about 5 %: {rate}");

    // Zombies: the whole pack is made of babies or of adults, and babies are quicker.
    let (mut baby_packs, mut packs) = (0, 0);
    for _ in 0..600 {
        let mut pack = Pack::default();
        let mut states = Vec::new();
        for _ in 0..3 {
            let id = spawn(&mut g, "minecraft:zombie", at(8.5, 8.5));
            let adult_speed = g.mobs[&id].attributes.speed;
            g.finalize_natural(id, &mut pack);
            let m = &g.mobs[&id];
            if m.appearance().baby {
                assert!((m.attributes.speed - adult_speed * 1.5).abs() < 1e-6);
            }
            states.push(m.appearance().baby);
            g.mobs.remove(&id);
        }
        assert!(states.iter().all(|b| *b == states[0]), "one state per pack");
        packs += 1;
        baby_packs += usize::from(states[0]);
    }
    let rate = baby_packs as f64 / packs as f64;
    assert!((0.02..0.09).contains(&rate), "about 5 %: {rate}");
}

#[test]
fn baby_zombies_stay_babies_across_a_save() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "saved", 2);
    let id = spawn(&mut g, "minecraft:husk", at(8.5, 8.5));
    g.mobs.get_mut(&id).unwrap().make_baby_zombie();
    let record = g.mobs[&id].to_record(g.ticks).expect("saved");
    let restored = g.restore_mob(record).expect("loaded");
    assert!(g.mobs[&restored].appearance().baby);
}

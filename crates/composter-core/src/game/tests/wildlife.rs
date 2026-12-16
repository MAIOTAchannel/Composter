//! The wild animals and water mobs of `mobs/wildlife.rs`, the enderman's carried block, the
//! drowned trident and the bounded ground navigator of `mobs/pathing.rs`.

use composter_data::spawns::Category;

use super::*;
use crate::game::mobs::spawning::pick_spawn;
use crate::game::rng::Rng;
use crate::session::{ProjectileKind, Rotation};

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn at(x: f64, z: f64) -> Position {
    Position { x, y: -60.0, z }
}

fn block(name: &str) -> BlockState {
    composter_data::blocks::default_state(name).unwrap()
}

fn spawn(g: &mut Game, name: &str, position: Position) -> i32 {
    g.spawn_mob(kind(name), position).unwrap()
}

fn fill(g: &mut Game, from: (i32, i32, i32), to: (i32, i32, i32), state: BlockState) {
    for x in from.0..=to.0 {
        for y in from.1..=to.1 {
            for z in from.2..=to.2 {
                g.set_block(BlockPos::new(x, y, z), state);
            }
        }
    }
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn place_player(g: &mut Game, c: &Client, position: Position) {
    let i = index_of(g, c);
    g.players[i].position = position;
    g.players[i].rotation = Rotation::default();
}

fn has_item(g: &Game, name: &str) -> bool {
    let item = composter_data::items::id(name).unwrap();
    g.items.values().any(|i| i.stack.item == item)
}

fn names(biome: &str, category: Category) -> std::collections::BTreeSet<&'static str> {
    let mut rng = Rng::new(11);
    (0..6000)
        .filter_map(|_| pick_spawn(biome, category, &mut rng).map(|e| e.name))
        .collect()
}

#[test]
fn the_new_species_are_chosen_from_their_biome_tables() {
    let taiga = names("minecraft:taiga", Category::Creature);
    assert!(taiga.contains("minecraft:fox"), "{taiga:?}");
    assert!(taiga.contains("minecraft:wolf"));
    let ocean = names("minecraft:deep_ocean", Category::WaterCreature);
    assert!(ocean.contains("minecraft:dolphin") && ocean.contains("minecraft:nautilus"));
    let warm = names("minecraft:warm_ocean", Category::WaterAmbient);
    assert!(warm.contains("minecraft:tropical_fish") || warm.contains("minecraft:pufferfish"));
    assert!(names("minecraft:lush_caves", Category::Axolotls).contains("minecraft:axolotl"));
    assert!(
        names("minecraft:plains", Category::UndergroundWaterCreature)
            .contains("minecraft:glow_squid")
    );
    assert!(names("minecraft:jungle", Category::Creature).contains("minecraft:parrot"));
    assert!(names("minecraft:nether_wastes", Category::Creature).contains("minecraft:strider"));
    assert!(names("minecraft:desert", Category::Creature).contains("minecraft:camel"));
    assert!(names("minecraft:frozen_peaks", Category::Creature).contains("minecraft:goat"));
    assert!(names("minecraft:snowy_plains", Category::Creature).contains("minecraft:polar_bear"));
}

#[test]
fn spawn_rules_use_the_vanilla_block_tags_and_depths() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "rules", 2);
    // The flat world's grass in daylight: foxes and pandas yes, camels (sand) no.
    assert!(g.spawn_rules("minecraft:fox", BlockPos::new(3, -60, 3)));
    assert!(g.spawn_rules("minecraft:panda", BlockPos::new(3, -60, 3)));
    assert!(!g.spawn_rules("minecraft:camel", BlockPos::new(3, -60, 3)));
    g.set_block(BlockPos::new(3, -61, 3), block("minecraft:sand"));
    assert!(g.spawn_rules("minecraft:camel", BlockPos::new(3, -60, 3)));
    assert!(g.spawn_rules("minecraft:turtle", BlockPos::new(3, -60, 3)));
    g.set_block(BlockPos::new(3, -61, 3), block("minecraft:stone"));
    assert!(g.spawn_rules("minecraft:goat", BlockPos::new(3, -60, 3)));
    assert!(!g.spawn_rules("minecraft:fox", BlockPos::new(3, -60, 3)));
    // Glow squid live 33 blocks under the sea level in dark water only.
    let sea = g.generator.sea_level();
    assert!(!g.spawn_rules("minecraft:glow_squid", BlockPos::new(3, sea - 5, 3)));
    // Water mobs only spawn in water and a strider only on a lava surface.
    assert!(
        g.spawn_natural("minecraft:dolphin", BlockPos::new(3, -60, 3))
            .is_none()
    );
    fill(&mut g, (6, -61, 6), (6, -61, 6), block("minecraft:lava"));
    assert!(
        g.spawn_natural("minecraft:strider", BlockPos::new(6, -61, 6))
            .is_some()
    );
    assert!(
        g.spawn_natural("minecraft:strider", BlockPos::new(9, -60, 9))
            .is_none()
    );
}

#[test]
fn natural_variants_are_rolled_and_both_editions_are_told() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "variants", 2);
    let fox = spawn(&mut g, "minecraft:fox", at(4.5, 4.5));
    assert_eq!(g.mobs[&fox].common.extra.get_str("Type"), Some("red"));
    assert_eq!(g.mobs[&fox].appearance().pose.variant, Some(0));
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..80 {
        let parrot = spawn(&mut g, "minecraft:parrot", at(5.5, 5.5));
        seen.insert(g.mobs[&parrot].appearance().pose.variant.unwrap());
        let llama = spawn(&mut g, "minecraft:llama", at(6.5, 6.5));
        assert!((0..4).contains(&g.mobs[&llama].appearance().pose.variant.unwrap()));
        g.mobs.remove(&parrot);
        g.mobs.remove(&llama);
    }
    assert_eq!(seen.len(), 5, "every parrot colour appears: {seen:?}");
    // Species-specific keys persist in the Anvil record.
    let axolotl = spawn(&mut g, "minecraft:axolotl", at(7.5, 7.5));
    g.mobs
        .get_mut(&axolotl)
        .unwrap()
        .common
        .extra
        .insert("Variant", 3i32);
    g.mobs
        .get_mut(&fox)
        .unwrap()
        .common
        .extra
        .insert("Type", "snow");
    for (id, expect) in [(axolotl, 3), (fox, 1)] {
        let record = g.mobs[&id].to_record(g.ticks).unwrap();
        g.mobs.remove(&id);
        let back = g.restore_mob(record).unwrap();
        assert_eq!(g.mobs[&back].appearance().pose.variant, Some(expect));
    }
}

#[test]
fn land_species_wander_and_water_species_swim_in_their_pool() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "wild", 2);
    fill(&mut g, (2, -62, 3), (9, -60, 10), block("minecraft:water"));
    let land = [
        "minecraft:fox",
        "minecraft:goat",
        "minecraft:llama",
        "minecraft:panda",
        "minecraft:armadillo",
        "minecraft:camel",
        "minecraft:frog",
        "minecraft:ocelot",
        "minecraft:zombie_horse",
    ];
    let land_ids: Vec<_> = land
        .iter()
        .enumerate()
        .map(|(i, n)| spawn(&mut g, n, at(-8.5 + i as f64 * 1.6, -8.5)))
        .collect();
    let water = [
        "minecraft:glow_squid",
        "minecraft:dolphin",
        "minecraft:pufferfish",
        "minecraft:tropical_fish",
        "minecraft:nautilus",
    ];
    let water_ids: Vec<_> = water
        .iter()
        .enumerate()
        .map(|(i, n)| {
            spawn(
                &mut g,
                n,
                Position {
                    x: 3.5 + i as f64,
                    y: -61.5,
                    z: 6.5,
                },
            )
        })
        .collect();
    let starts: Vec<_> = water_ids.iter().map(|id| g.mobs[id].position).collect();
    let bird = spawn(
        &mut g,
        "minecraft:parrot",
        Position {
            x: 0.5,
            y: -55.0,
            z: 20.5,
        },
    );
    let start: Vec<_> = land_ids.iter().map(|id| g.mobs[id].position).collect();
    let bird_start = g.mobs[&bird].position;
    for _ in 0..240 {
        step(&mut g);
        for (n, id) in water_ids.iter().enumerate() {
            let Some(m) = g.mobs.get(id) else {
                panic!("{} vanished", water[n]);
            };
            let p = m.position;
            // The top layer of the pool spreads over the flat ground, so the water mobs may
            // follow it; they must stay in water.
            let cell = BlockPos::new(p.x.floor() as i32, (p.y + 0.2).floor() as i32, p.z.floor() as i32);
            assert!(
                g.block_at(cell)
                    .is_some_and(|s| composter_data::blocks::fluid(s).is_some())
                    && p.y < -58.8,
                "{} left the pool: {p:?}",
                water[n]
            );
        }
    }
    let moved = land_ids
        .iter()
        .zip(&start)
        .filter(|(id, s)| (g.mobs[*id].position.x - s.x).hypot(g.mobs[*id].position.z - s.z) > 0.4)
        .count();
    assert!(moved >= 6, "{moved} of {} wandered", land.len());
    for id in &land_ids {
        assert!(g.mobs[id].position.y > -61.0, "stayed on the floor");
    }
    let swam = water_ids
        .iter()
        .zip(&starts)
        .filter(|(id, s)| {
            let p = g.mobs[*id].position;
            (p.x - s.x).hypot(p.z - s.z) > 0.3 || (p.y - s.y).abs() > 0.2
        })
        .count();
    assert!(swam >= 4, "{swam} of 5 swam");
    let b = g.mobs[&bird].position;
    assert!(
        (b.x - bird_start.x).hypot(b.z - bird_start.z) > 0.5,
        "the parrot flew"
    );
}

#[test]
fn a_strider_floats_on_lava() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "lava", 2);
    fill(&mut g, (2, -64, 2), (12, -62, 12), block("minecraft:lava"));
    let strider = spawn(
        &mut g,
        "minecraft:strider",
        Position {
            x: 7.5,
            y: -61.9,
            z: 7.5,
        },
    );
    g.mobs.get_mut(&strider).unwrap().persistence_required = true;
    run(&mut g, 200);
    let p = g.mobs[&strider].position;
    assert!(p.y > -63.2 && p.y < -61.0, "floats at the surface: {p:?}");
    assert!(g.mobs[&strider].health > 0.0, "lava does not hurt it");
}

#[test]
fn foxes_hunt_chickens_and_bears_defend_their_cubs_and_themselves() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "hunt", 2);
    place_player(&mut g, &c, at(40.5, 40.5));
    let chicken = spawn(&mut g, "minecraft:chicken", at(4.5, 4.5));
    g.mobs.get_mut(&chicken).unwrap().persistence_required = true;
    let fox = spawn(&mut g, "minecraft:fox", at(8.5, 4.5));
    g.mobs.get_mut(&fox).unwrap().persistence_required = true;
    let before = g.mobs[&chicken].health;
    let mut bitten = false;
    // A chicken strolls at the vanilla pace (about 0.14 blocks a tick), so the hunt can take a while.
    for _ in 0..900 {
        step(&mut g);
        bitten |= g.mobs.get(&chicken).is_none_or(|m| m.health < before);
        if bitten {
            break;
        }
    }
    assert!(bitten, "the fox caught the chicken");
    // A polar bear is calm until it is hurt, then goes for the player.
    g.mobs.clear();
    place_player(&mut g, &c, at(3.5, 3.5));
    let bear = spawn(&mut g, "minecraft:polar_bear", at(8.5, 3.5));
    g.mobs.get_mut(&bear).unwrap().persistence_required = true;
    run(&mut g, 100);
    assert_eq!(player(&g, &c).health, 20.0, "calm");
    g.hurt_mob(bear, at(3.5, 3.5), 1.0);
    run(&mut g, 200);
    assert!(player(&g, &c).health < 20.0, "it fights back");
}

#[test]
fn a_mother_polar_bear_defends_her_cub() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "cub", 2);
    place_player(&mut g, &c, at(3.5, 3.5));
    let player_health = player(&g, &c).health;
    let mother = spawn(&mut g, "minecraft:polar_bear", at(7.5, 3.5));
    let cub = spawn(&mut g, "minecraft:polar_bear", at(8.5, 3.5));
    for id in [mother, cub] {
        g.mobs.get_mut(&id).unwrap().persistence_required = true;
    }
    g.mobs.get_mut(&cub).unwrap().make_baby();
    run(&mut g, 200);
    assert!(
        player(&g, &c).health < player_health,
        "the mother defends the cub"
    );
}

#[test]
fn babies_keep_their_age_and_loot_follows_the_tables() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "loot", 2);
    let goat = spawn(&mut g, "minecraft:goat", at(5.5, 5.5));
    g.mobs.get_mut(&goat).unwrap().make_baby();
    let record = g.mobs[&goat].to_record(g.ticks).unwrap();
    g.mobs.remove(&goat);
    let back = g.restore_mob(record).unwrap();
    assert!(g.mobs[&back].baby_ticks > 0, "the baby goat keeps its age");
    assert!(g.mobs[&back].appearance().baby);
    for _ in 0..60 {
        for name in [
            "minecraft:polar_bear",
            "minecraft:glow_squid",
            "minecraft:parrot",
            "minecraft:strider",
            "minecraft:panda",
            "minecraft:llama",
            "minecraft:pufferfish",
        ] {
            let id = spawn(&mut g, name, at(8.5, 8.5));
            g.kill_mob(id, false);
        }
    }
    assert!(has_item(&g, "minecraft:cod") && has_item(&g, "minecraft:salmon"));
    assert!(has_item(&g, "minecraft:glow_ink_sac"));
    assert!(has_item(&g, "minecraft:feather"));
    assert!(has_item(&g, "minecraft:string"));
    assert!(has_item(&g, "minecraft:bamboo"));
    assert!(has_item(&g, "minecraft:leather"));
    assert!(has_item(&g, "minecraft:pufferfish"));
}

#[test]
fn an_enderman_picks_up_and_puts_down_blocks_and_drops_what_it_carries() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "carry", 2);
    let enderman = spawn(&mut g, "minecraft:enderman", at(8.5, 8.5));
    g.mobs.get_mut(&enderman).unwrap().persistence_required = true;
    // Grass blocks around it, which an enderman can hold.
    fill(
        &mut g,
        (9, -60, 6),
        (10, -59, 10),
        block("minecraft:grass_block"),
    );
    let mut carried = None;
    for _ in 0..4000 {
        g.enderman_blocks(enderman);
        carried = g.mobs[&enderman].carried_block();
        if carried.is_some() {
            break;
        }
    }
    let state = carried.expect("picked a block up");
    assert_eq!(composter_data::blocks::name(state), Some("minecraft:grass_block"));
    let pose = g.mobs[&enderman].appearance().pose;
    assert_eq!(pose.carried, Some(state.0), "clients are told the block");
    // It survives a save.
    let record = g.mobs[&enderman].to_record(g.ticks).unwrap();
    let copy = g.restore_mob(record).unwrap();
    assert_eq!(g.mobs[&copy].carried_block(), Some(state));
    // Eventually it puts the block down again.
    for _ in 0..40_000 {
        g.enderman_blocks(enderman);
        if g.mobs[&enderman].carried_block().is_none() {
            break;
        }
    }
    assert!(
        g.mobs[&enderman].carried_block().is_none(),
        "it put the block down"
    );
    // Dying with a block drops it.
    g.mobs.get_mut(&copy).unwrap().common.extra.insert(
        "carriedBlockState",
        composter_nbt::Tag::Compound(composter_nbt::Compound::new().with("Name", "minecraft:sand")),
    );
    g.kill_mob(copy, false);
    assert!(has_item(&g, "minecraft:sand"));
}

#[test]
fn a_drowned_with_a_trident_throws_it() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "trident", 2);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 18_000;
    place_player(&mut g, &c, at(9.5, 0.5));
    let drowned = spawn(&mut g, "minecraft:drowned", at(2.5, 0.5));
    g.mobs.get_mut(&drowned).unwrap().persistence_required = true;
    g.mobs
        .get_mut(&drowned)
        .unwrap()
        .set_equipment("mainhand", "minecraft:trident");
    let before = player(&g, &c).health;
    let mut thrown = false;
    for _ in 0..200 {
        step(&mut g);
        thrown |= g
            .projectiles
            .values()
            .any(|p| p.kind == ProjectileKind::Trident && p.owner == drowned);
    }
    assert!(thrown, "a trident flew");
    assert!(player(&g, &c).health < before, "and hit the player");
}

#[test]
fn drowned_ignore_dry_players_by_day() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "day", 2);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 6_000;
    place_player(&mut g, &c, at(5.5, 0.5));
    let drowned = spawn(&mut g, "minecraft:drowned", at(2.5, 0.5));
    g.mobs.get_mut(&drowned).unwrap().persistence_required = true;
    run(&mut g, 40);
    assert_eq!(player(&g, &c).health, 20.0);
}

#[test]
fn the_navigator_walks_around_walls_and_up_steps_within_its_bounds() {
    let mut g = game(2, 4);
    let c = loaded(&mut g, "path", 2);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 18_000;
    let stone = block("minecraft:stone");
    // A wall between the zombie and the player with an opening at z = 4.
    fill(&mut g, (6, -60, -8), (6, -58, 3), stone);
    fill(&mut g, (6, -60, 5), (6, -58, 12), stone);
    let probe = spawn(&mut g, "minecraft:zombie", at(2.5, 0.5));
    g.mobs.get_mut(&probe).unwrap().persistence_required = true;
    g.mobs.get_mut(&probe).unwrap().on_ground = true;
    let route = g.plan_path(probe, [10, -60, 0], 1).expect("a path");
    assert!(route.can_reach(), "a route exists through the gap");
    assert!(
        route.nodes().iter().any(|c| c.x == 6 && c.z == 4),
        "the route goes through the gap at z = 4: {:?}",
        route.nodes()
    );
    // An enclosed goal ends at the closest reachable cell instead of searching forever.
    fill(&mut g, (20, -60, -3), (24, -58, 3), stone);
    fill(&mut g, (21, -60, -2), (23, -58, 2), BlockState::AIR);
    let far = g.plan_path(probe, [22, -60, 0], 1).expect("a partial path");
    assert!(!far.can_reach() && far.node_count() < 100, "ends at the closest reachable cell");
    g.mobs.remove(&probe);
    // The zombie follows the route and reaches the player behind the wall.
    place_player(&mut g, &c, at(10.5, 0.5));
    let zombie = spawn(&mut g, "minecraft:zombie", at(2.5, 0.5));
    g.mobs.get_mut(&zombie).unwrap().persistence_required = true;
    let mut got_through = false;
    for _ in 0..400 {
        step(&mut g);
        got_through |= g.mobs[&zombie].position.x > 7.0;
    }
    assert!(
        got_through,
        "the zombie got past the wall: {:?}",
        g.mobs[&zombie].position
    );
    assert!(player(&g, &c).health < 20.0, "and bit");
}

#[test]
fn zombies_notice_a_player_35_blocks_away() {
    let mut g = game(2, 6);
    let c = loaded(&mut g, "range", 2);
    g.world.difficulty = composter_world::Difficulty::Normal;
    g.world.time_of_day = 18_000;
    place_player(&mut g, &c, at(0.5, 30.5));
    let zombie = spawn(&mut g, "minecraft:zombie", at(0.5, 0.5));
    g.mobs.get_mut(&zombie).unwrap().persistence_required = true;
    // The target is found 1 in 5 goal ticks and `MeleeAttackGoal` checks at most once in 20.
    run(&mut g, 80);
    assert!(
        g.mobs[&zombie].position.z > 2.5,
        "{:?}",
        g.mobs[&zombie].position
    );
}

#[test]
fn axolotls_hunt_fish_in_the_water() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "axolotl", 2);
    fill(&mut g, (2, -62, 3), (9, -60, 10), block("minecraft:water"));
    let fish = spawn(
        &mut g,
        "minecraft:cod",
        Position {
            x: 5.5,
            y: -61.5,
            z: 6.5,
        },
    );
    let axolotl = spawn(
        &mut g,
        "minecraft:axolotl",
        Position {
            x: 7.5,
            y: -61.5,
            z: 6.5,
        },
    );
    g.mobs.get_mut(&axolotl).unwrap().persistence_required = true;
    run(&mut g, 400);
    assert!(
        g.mobs
            .get(&fish)
            .is_none_or(|m| m.health < m.attributes.health),
        "the fish was bitten"
    );
}

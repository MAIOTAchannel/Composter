//! Burning entities, fire blocks, TNT, explosions and the creeper.

use composter_data::blocks;
use composter_world::Difficulty;

use super::*;
use crate::game::explosion::{self, Interaction, Source, Spec};
use crate::session::{GameMode, MobState, Position};

fn block(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

fn is_fire(g: &Game, pos: BlockPos) -> bool {
    matches!(name_at(g, pos), "minecraft:fire" | "minecraft:soul_fire")
}

fn survival(g: &mut Game, name: &str) -> Client {
    let c = loaded(g, name, 2);
    set_mode(g, &c, GameMode::Survival);
    c
}

/// Fire blocks in the cube `[lo, hi]` around the origin plane.
fn fires(g: &Game, lo: i32, hi: i32) -> Vec<BlockPos> {
    let mut out = Vec::new();
    for x in lo..=hi {
        for z in lo..=hi {
            for y in -61..=-58 {
                let pos = BlockPos::new(x, y, z);
                if is_fire(g, pos) {
                    out.push(pos);
                }
            }
        }
    }
    out
}

fn tick_all_fires(g: &mut Game, lo: i32, hi: i32) {
    for pos in fires(g, lo, hi) {
        if let Some(state) = g
            .block_at(pos)
            .filter(|s| blocks::name(*s) == Some("minecraft:fire"))
        {
            g.tick_fire_block(pos, state);
        }
    }
}

/// A plank plateau with fire in the middle; returns the surviving planks and fire after
/// `rounds` fire ticks of a game with the default seed.
fn burn_plateau(rounds: usize) -> (Vec<BlockPos>, Vec<BlockPos>) {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "arsonist");
    let planks = block("minecraft:oak_planks");
    for x in 20..=26 {
        for z in 20..=26 {
            g.set_block(BlockPos::new(x, -60, z), planks);
        }
    }
    g.set_block(BlockPos::new(23, -59, 23), block("minecraft:fire"));
    for _ in 0..rounds {
        tick_all_fires(&mut g, 18, 28);
    }
    let mut left = Vec::new();
    for x in 20..=26 {
        for z in 20..=26 {
            let pos = BlockPos::new(x, -60, z);
            if name_at(&g, pos) == "minecraft:oak_planks" {
                left.push(pos);
            }
        }
    }
    (left, fires(&g, 18, 28))
}

#[test]
fn fire_spread_is_deterministic_with_a_seeded_rng_and_burns_planks() {
    let first = burn_plateau(60);
    let second = burn_plateau(60);
    assert_eq!(first, second, "the same seed burns the same cells");
    assert!(
        first.0.len() < 49,
        "some planks burned: {} left",
        first.0.len()
    );
}

#[test]
fn ignition_odds_of_the_burnable_table_match_vanilla() {
    use crate::game::fire::flammability;
    assert_eq!(flammability(block("minecraft:oak_planks")), (5, 20));
    assert_eq!(flammability(block("minecraft:white_wool")), (30, 60));
    assert_eq!(flammability(block("minecraft:tnt")), (15, 100));
    assert_eq!(flammability(block("minecraft:stone")), (0, 0));
}

#[test]
fn fire_on_bare_ground_burns_out_and_netherrack_fire_does_not() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "watcher");
    let plain = BlockPos::new(24, -60, 24);
    let eternal = BlockPos::new(28, -60, 24);
    g.set_block(BlockPos::new(28, -61, 24), block("minecraft:netherrack"));
    g.set_block(plain, block("minecraft:fire"));
    g.set_block(eternal, block("minecraft:fire"));
    for _ in 0..2000 {
        tick_all_fires(&mut g, 20, 30);
        if !is_fire(&g, plain) {
            break;
        }
    }
    assert!(!is_fire(&g, plain), "fire without fuel burns out");
    assert!(is_fire(&g, eternal), "netherrack keeps its fire");
}

#[test]
fn rain_extinguishes_fire_but_not_infiniburn() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "rainy");
    g.set_weather(0, 100_000, true, false);
    let plain = BlockPos::new(24, -60, 24);
    let eternal = BlockPos::new(28, -60, 24);
    g.set_block(BlockPos::new(28, -61, 24), block("minecraft:netherrack"));
    g.set_block(plain, block("minecraft:fire"));
    g.set_block(eternal, block("minecraft:fire"));
    for _ in 0..200 {
        tick_all_fires(&mut g, 20, 30);
    }
    assert!(!is_fire(&g, plain), "rain put the fire out");
    assert!(is_fire(&g, eternal), "infiniburn ignores rain");
}

#[test]
fn a_fire_block_schedules_its_own_tick_and_is_removed_when_unsupported() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "ticker");
    let pos = BlockPos::new(24, -60, 24);
    g.set_block(pos, block("minecraft:fire"));
    assert!(
        g.chunks.queued_ticks().any(|p| p == pos),
        "placing fire schedules the first tick"
    );
    for _ in 0..45 {
        step(&mut g);
    }
    assert!(
        g.chunks.queued_ticks().any(|p| p == pos) || !is_fire(&g, pos),
        "a standing fire keeps ticking"
    );
    g.set_block(BlockPos::new(24, -61, 24), BlockState::AIR);
    g.put_block(pos, block("minecraft:fire"));
    let state = g.block_at(pos).unwrap();
    g.tick_fire_block(pos, state);
    assert!(!is_fire(&g, pos), "fire without support is removed");
}

#[test]
fn burning_hurts_one_point_per_second_and_water_puts_it_out() {
    let mut g = game(2, 2);
    let c = survival(&mut g, "torch");
    let id = player(&g, &c).entity_id;
    player_mut(&mut g, &c).position = Position {
        x: 40.5,
        y: -60.0,
        z: 40.5,
    };
    player_mut(&mut g, &c).food = 6; // no natural regeneration while burning
    step(&mut g);
    let before = player(&g, &c).health;
    assert!(g.set_on_fire(id, 100));
    for _ in 0..41 {
        step(&mut g);
    }
    let lost = before - player(&g, &c).health;
    assert!(
        lost >= 2.0 - 1e-3,
        "two burn ticks in 41 ticks, lost {lost}"
    );
    assert!(player(&g, &c).fire_ticks > 0);
    // Standing in water extinguishes.
    let feet = BlockPos::new(40, -60, 40);
    g.set_block(feet, block("minecraft:water"));
    step(&mut g);
    step(&mut g);
    assert_eq!(player(&g, &c).fire_ticks, 0);
}

#[test]
fn a_burning_mob_takes_damage_and_shows_the_fire_flag() {
    let mut g = game(2, 2);
    let mut c = survival(&mut g, "bystander");
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let id = g
        .spawn_mob(
            cow,
            Position {
                x: 4.5,
                y: -60.0,
                z: 4.5,
            },
        )
        .expect("spawned");
    step(&mut g);
    c.drain();
    assert!(g.set_on_fire(id, 100));
    for _ in 0..22 {
        step(&mut g);
    }
    let state = g.mobs[&id].appearance();
    assert!(
        state.health <= 9.0 + 1e-3,
        "burned at least once: {}",
        state.health
    );
    assert!(state.burning);
    assert!(c.drain().iter().any(|u| matches!(
        u,
        ViewUpdate::EntityMobState { mob, .. } if mob.burning
    )));
}

fn prime(g: &mut Game, pos: BlockPos) -> i32 {
    g.set_block(pos, block("minecraft:tnt"));
    assert!(g.ignite_tnt_block(pos, crate::game::tnt::Prime::Redstone));
    *g.tnts.keys().next_back().expect("primed")
}

#[test]
fn primed_tnt_burns_an_80_tick_fuse_then_blows_a_crater() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "far");
    let pos = BlockPos::new(30, -60, 30);
    let id = prime(&mut g, pos);
    assert_eq!(name_at(&g, pos), "minecraft:air");
    assert_eq!(g.tnts[&id].fuse, 80);
    for _ in 0..79 {
        step(&mut g);
    }
    assert_eq!(g.tnts[&id].fuse, 1);
    step(&mut g);
    assert!(g.tnts.is_empty(), "the TNT exploded");
    // The ground below it was blown away.
    assert_eq!(name_at(&g, BlockPos::new(30, -61, 30)), "minecraft:air");
}

#[test]
fn an_exploding_tnt_primes_a_neighbour_with_a_short_fuse() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "far");
    let first = prime(&mut g, BlockPos::new(30, -57, 30));
    g.tnts.get_mut(&first).unwrap().fuse = 1;
    let neighbour = BlockPos::new(32, -57, 30);
    g.set_block(neighbour, block("minecraft:tnt"));
    step(&mut g);
    assert!(!g.tnts.contains_key(&first));
    assert_eq!(
        name_at(&g, neighbour),
        "minecraft:air",
        "the block was blown away"
    );
    let chained = g.tnts.values().next().expect("chain reaction primed TNT");
    assert!(
        (10..=29).contains(&chained.fuse),
        "fuse {} is 10 to 29",
        chained.fuse
    );
}

#[test]
fn redstone_power_next_to_tnt_ignites_it() {
    let mut g = game(2, 2);
    let _c = survival(&mut g, "far");
    let pos = BlockPos::new(30, -60, 30);
    g.set_block(pos, block("minecraft:tnt"));
    g.apply_block_changes(
        &[(
            BlockPos::new(30, -60, 31),
            block("minecraft:redstone_block"),
        )],
        crate::game::blocks::ContainerFate::Drop,
    );
    step(&mut g);
    step(&mut g);
    assert_eq!(g.tnts.len(), 1);
}

/// `random` that always returns the middle: every ray starts with exactly the radius.
fn middle() -> f32 {
    0.5
}

fn box_world(
    center: BlockPos,
    name: &'static str,
    half: i32,
) -> impl Fn(BlockPos) -> explosion::Resistance {
    let state = block(name);
    move |pos| {
        let inside = (pos.x - center.x).abs() <= half
            && (pos.y - center.y).abs() <= half
            && (pos.z - center.z).abs() <= half;
        Some(inside.then(|| blocks::explosion_resistance(state)))
    }
}

fn centre(c: BlockPos) -> [f64; 3] {
    [
        f64::from(c.x) + 0.5,
        f64::from(c.y) + 0.5,
        f64::from(c.z) + 0.5,
    ]
}

#[test]
fn a_solid_stone_box_only_loses_its_centre_cell() {
    // Power 4.0; the first step costs (6 + 0.3) * 0.3 = 1.89 (2.11 left, destroyed), the
    // second 0.225 + 1.89 > 1.885 (not destroyed).
    let c = BlockPos::new(100, 70, 100);
    let mut random = middle;
    let set = explosion::exploded_positions(
        centre(c),
        4.0,
        &mut random,
        &box_world(c, "minecraft:stone", 6),
    );
    assert_eq!(set.into_iter().collect::<Vec<_>>(), vec![c]);
}

#[test]
fn obsidian_resists_the_blast_entirely() {
    let c = BlockPos::new(100, 70, 100);
    let mut random = middle;
    let set = explosion::exploded_positions(
        centre(c),
        4.0,
        &mut random,
        &box_world(c, "minecraft:obsidian", 6),
    );
    assert!(set.is_empty(), "1200 resistance stops every ray at once");
}

#[test]
fn a_dirt_box_is_dug_two_cells_along_each_axis() {
    // Per step a dirt ray pays (0.5 + 0.3) * 0.3 + 0.225 = 0.465 from 4.0: the ninth step
    // (index 8, 0.28 left, 0.04 after the cell) is the last, at 0.5 + 8 * 0.3 = 2.9 cells.
    let c = BlockPos::new(100, 70, 100);
    let mut random = middle;
    let set = explosion::exploded_positions(
        centre(c),
        4.0,
        &mut random,
        &box_world(c, "minecraft:dirt", 9),
    );
    let at = |dx, dy, dz| set.contains(&BlockPos::new(c.x + dx, c.y + dy, c.z + dz));
    for (dx, dy, dz) in [
        (2, 0, 0),
        (-2, 0, 0),
        (0, 2, 0),
        (0, -2, 0),
        (0, 0, 2),
        (0, 0, -2),
    ] {
        assert!(at(dx, dy, dz), "({dx},{dy},{dz}) is destroyed");
    }
    for (dx, dy, dz) in [(3, 0, 0), (-3, 0, 0), (0, 3, 0), (0, 0, 3), (0, 0, -3)] {
        assert!(!at(dx, dy, dz), "({dx},{dy},{dz}) survives");
    }
    assert!(
        set.iter()
            .all(|p| (p.x - c.x).abs() <= 2 && (p.y - c.y).abs() <= 2 && (p.z - c.z).abs() <= 2)
    );
}

#[test]
fn blocklike_entity_contact_matches_the_26_3_server_entity_pass() {
    use crate::game::{armor_stand::Stand, hanging::Decor};
    use composter_world::gamerules::Rule;
    // BlocklikeContactProbe.java: no terrain in range, no secondary support
    // losses. A live cow checks that a protected frame does not mean immunity
    // for ordinary mobs. A removed creeper is still the cause of its event.
    for grief in [true, false] {
        for (name, mob, interaction) in [
            ("creeper", true, if grief { Interaction::DestroyWithDecay } else { Interaction::Keep }),
            ("mob_keep", true, Interaction::Keep),
            ("mob_destroy", true, Interaction::Destroy),
            ("keep", false, Interaction::Keep),
            ("destroy", false, Interaction::Destroy),
            ("decay", false, Interaction::DestroyWithDecay),
            ("wind", false, Interaction::Trigger { player_charge: true }),
            ("breeze", true, Interaction::Trigger { player_charge: false }),
        ] {
            let mut g = game(2, 3);
            let _c = loaded(&mut g, "observer", 2);
            g.world.rules.set_flag(Rule::MobGriefing, grief);
            let frame = g.put_hanging(BlockPos::new(9, -40, 8), Face::East, Decor::Frame {
                glow: false, item: None, rotation: 0, drop_chance: 1.0, invisible: false, fixed: false,
            });
            let at = Position { x: 8.5, y: -40.0, z: 9.5 };
            let stand = g.put_hanging(BlockPos::new(8, -40, 9), Face::Up, Decor::ArmorStand(Box::new(Stand::new(at, 0.0))));
            let item = g.spawn_item_raw(
                Position { x: 7.5, y: -40.0, z: 8.5 }, stack("minecraft:stick", 1), Velocity::default(), 0,
            ).unwrap();
            let cow = g.spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(),
                Position { x: 8.5, y: -40.0, z: 7.5 }).unwrap();
            let health = g.mobs[&cow].health;
            g.explode(Spec {
                center: [8.5, -39.5, 8.5], radius: 3.0, fire: false, interaction,
                source: Source { mob: mob.then_some(1_000_000), entity: mob || name == "wind" },
            });
            let frame_gone = !g.hangings.contains_key(&frame);
            let stand_gone = !g.hangings.contains_key(&stand);
            let item_result = match g.items.get(&item) {
                None => "removed",
                Some(it) if it.velocity != Velocity::default() => "pushed",
                Some(_) => "still",
            };
            let hurt = g.mobs.get(&cow).is_none_or(|m| m.health < health);
            eprintln!("blocklike\t{name}\t{grief}\t{frame_gone}\t{stand_gone}\t{item_result}\t{hurt}");
            let expected = match (name, grief) {
                ("wind" | "breeze", _) => (false, false, "still", false),
                ("creeper" | "keep" | "mob_keep", false) => (false, false, "still", true),
                ("mob_destroy", false) => (true, false, "pushed", true),
                _ => (true, true, "removed", true),
            };
            assert_eq!((frame_gone, stand_gone, item_result, hurt), expected, "{name} grief={grief}");
        }
    }
}

#[test]
fn an_explosion_hurts_and_pushes_entities_by_distance_and_destroys_items() {
    let mut g = game(2, 2);
    g.world.difficulty = Difficulty::Normal;
    let mut c = survival(&mut g, "victim");
    // High above the ground so that nothing but air lies in between.
    let y = -40.0;
    player_mut(&mut g, &c).position = Position { x: 6.5, y, z: 0.5 };
    let cow = composter_data::entities::id("minecraft:cow").unwrap();
    let mob = g
        .spawn_mob(cow, Position { x: 0.5, y, z: 6.5 })
        .expect("spawned");
    let item = g.spawn_item_raw(
        Position { x: -2.5, y, z: 0.5 },
        stack("minecraft:stick", 1),
        Velocity::default(),
        0,
    );
    c.drain();
    let before = player(&g, &c).health;
    g.explode(Spec {
        center: [0.5, y, 0.5],
        radius: 4.0,
        fire: false,
        interaction: Interaction::Destroy,
        source: Source::default(),
    });
    // p = (1 - 6 / 8) = 0.25, damage = (p * p + p) / 2 * 7 * 8 + 1 = 9.75 (26.3 does not
    // truncate it).
    assert_eq!(before - player(&g, &c).health, 9.75);
    assert_eq!(g.mobs[&mob].appearance().health, 0.25);
    assert!(
        !g.items.contains_key(&item.expect("spawned")),
        "the item was destroyed"
    );
    let push = c
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Explosion { knockback, .. } => knockback,
            _ => None,
        })
        .expect("knockback was sent to the pushed player");
    let magnitude = (push.x * push.x + push.y * push.y + push.z * push.z).sqrt();
    assert!(
        (magnitude - 0.25).abs() < 1e-3,
        "pushed with strength p: {magnitude}"
    );
    assert!(
        push.x > 0.0 && push.y > 0.0,
        "away from the centre, upwards by the eye offset"
    );
}

fn creeper_scene(g: &mut Game) -> (Client, i32) {
    g.world.difficulty = Difficulty::Normal;
    let c = survival(g, "target");
    let creeper = composter_data::entities::id("minecraft:creeper").unwrap();
    player_mut(g, &c).position = Position {
        x: 0.5,
        y: -60.0,
        z: 0.5,
    };
    let id = g
        .spawn_mob(
            creeper,
            Position {
                x: 2.5,
                y: -60.0,
                z: 0.5,
            },
        )
        .expect("creeper");
    (c, id)
}

fn creeper_state(g: &Game, id: i32) -> MobState {
    g.mobs[&id].appearance()
}

#[test]
fn a_creeper_swells_beside_a_player_and_explodes_after_thirty_ticks() {
    let mut g = game(2, 2);
    let (mut c, id) = creeper_scene(&mut g);
    step(&mut g);
    let state = creeper_state(&g, id).creeper.expect("a creeper");
    assert_eq!(state.swell_dir, 1);
    c.drain();
    for _ in 0..40 {
        step(&mut g);
        if !g.mobs.contains_key(&id) {
            break;
        }
    }
    assert!(!g.mobs.contains_key(&id), "the creeper exploded");
    let radius = c
        .drain()
        .into_iter()
        .find_map(|u| match u {
            ViewUpdate::Explosion { radius, .. } => Some(radius),
            _ => None,
        })
        .expect("an explosion was shown");
    assert_eq!(radius, 3.0);
    assert!(
        player(&g, &c).health < 20.0 || player(&g, &c).dead,
        "the blast hurt the player"
    );
}

#[test]
fn a_creeper_deflates_when_the_player_leaves() {
    let mut g = game(2, 2);
    let (c, id) = creeper_scene(&mut g);
    for _ in 0..10 {
        step(&mut g);
    }
    assert_eq!(creeper_state(&g, id).creeper.unwrap().swell_dir, 1);
    player_mut(&mut g, &c).position = Position {
        x: -12.5,
        y: -60.0,
        z: 0.5,
    };
    for _ in 0..15 {
        step(&mut g);
    }
    let state = creeper_state(&g, id).creeper.unwrap();
    assert_eq!(state.swell_dir, -1);
    assert!(g.mobs.contains_key(&id), "the creeper did not explode");
}

#[test]
fn a_creeper_lit_with_flint_and_steel_explodes_even_without_a_target() {
    let mut g = game(2, 2);
    let (c, id) = creeper_scene(&mut g);
    set_mode(&mut g, &c, GameMode::Creative);
    assert!(g.ignite_creeper(id));
    for _ in 0..31 {
        step(&mut g);
    }
    assert!(!g.mobs.contains_key(&id));
}

#[test]
fn a_charged_creeper_blows_with_double_radius() {
    let mut g = game(2, 2);
    let (mut c, id) = creeper_scene(&mut g);
    g.charge_creeper(id, None);
    assert!(creeper_state(&g, id).creeper.unwrap().powered);
    c.drain();
    for _ in 0..40 {
        step(&mut g);
    }
    let radius = c.drain().into_iter().find_map(|u| match u {
        ViewUpdate::Explosion { radius, .. } => Some(radius),
        _ => None,
    });
    assert_eq!(radius, Some(6.0));
}

#[test]
fn a_creeper_and_primed_tnt_survive_a_save_and_restore() {
    let mut g = game(2, 2);
    let (_c, id) = creeper_scene(&mut g);
    g.charge_creeper(id, None);
    g.ignite_creeper(id);
    let record = g.mobs[&id].to_record(g.ticks).expect("storable");
    assert_eq!(
        record.common.extra.get("powered"),
        Some(&composter_nbt::Tag::Byte(1))
    );
    assert_eq!(
        record.common.extra.get("ignited"),
        Some(&composter_nbt::Tag::Byte(1))
    );
    assert_eq!(
        record.common.extra.get("Fuse"),
        Some(&composter_nbt::Tag::Short(30))
    );
    assert_eq!(
        record.common.extra.get("ExplosionRadius"),
        Some(&composter_nbt::Tag::Byte(3))
    );
    g.mobs.remove(&id);
    let again = g.restore_mob(record.clone()).expect("restored");
    let state = creeper_state(&g, again).creeper.unwrap();
    assert!(state.powered && state.ignited);
    assert_eq!(g.mobs[&again].to_record(g.ticks).unwrap(), record);

    let tnt = prime(&mut g, BlockPos::new(30, -60, 30));
    g.tnts.get_mut(&tnt).unwrap().fuse = 37;
    let stored = g.tnts[&tnt].to_record();
    g.tnts.remove(&tnt);
    let back = g.restore_tnt(stored.clone()).expect("restored");
    assert_eq!(g.tnts[&back].fuse, 37);
    assert_eq!(g.tnts[&back].to_record(), stored);
}

#[test]
fn lightning_burns_hurts_and_charges_creepers() {
    let mut g = game(2, 2);
    g.world.difficulty = Difficulty::Normal;
    let c = survival(&mut g, "struck");
    let creeper = composter_data::entities::id("minecraft:creeper").unwrap();
    player_mut(&mut g, &c).position = Position {
        x: 0.5,
        y: -60.0,
        z: 0.5,
    };
    let id = g
        .spawn_mob(
            creeper,
            Position {
                x: 20.5,
                y: -60.0,
                z: 20.5,
            },
        )
        .unwrap();
    // Out of the player's reach, the creeper alone is struck.
    g.spawn_lightning(Position {
        x: 20.5,
        y: -60.0,
        z: 20.5,
    });
    g.tick_lightning();
    assert!(creeper_state(&g, id).creeper.unwrap().powered);
    assert!(is_fire(&g, BlockPos::new(20, -60, 20)) || creeper_state(&g, id).burning);
    // The player beside a bolt takes 5 damage and burns.
    let before = player(&g, &c).health;
    g.spawn_lightning(Position {
        x: 0.5,
        y: -60.0,
        z: 0.5,
    });
    g.tick_lightning();
    assert!(before - player(&g, &c).health >= 5.0 - 1e-3);
    assert!(player(&g, &c).fire_ticks > 0);
}

mod impact;

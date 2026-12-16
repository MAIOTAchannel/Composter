//! The End boss fight: crystals, the dragon, the fight state, gateways and the respawn ritual.

use composter_data::blocks;
use composter_world::persist::EndFightData;
use composter_world::{ChunkPos, Dimension, Rotation};

use super::*;
use crate::game::crystals::CrystalHit;
use crate::game::end_fight::{EndFight, RespawnStage, podium_blocks};
use crate::game::gateways::{exit_direction, tallest_block};
use crate::game::mobs::dragon::{
    BODY, HEAD, HitSource, NECK, Phase, Breaks, dragon_breaks, part_damage,
};
use crate::session::{BossBarUpdate, GameMode, Position, ViewUpdate};

fn block(name: &str) -> BlockState {
    blocks::default_state(name).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn name_at(g: &Game, pos: BlockPos) -> &'static str {
    blocks::name(g.block_at(pos).expect("loaded")).unwrap_or("?")
}

/// A game with the End active and the chunks around the podium loaded.
fn end_game() -> Game {
    let mut g = game(2, 2);
    g.enter(Dimension::End);
    for x in -2..=2 {
        for z in -2..=2 {
            assert!(g.chunks.ensure(ChunkPos { x, z }));
        }
    }
    g
}

fn dragon(g: &mut Game) -> i32 {
    g.create_new_dragon().expect("a dragon")
}

fn health(g: &Game, id: i32) -> f32 {
    g.mobs[&id].appearance().health
}

#[test]
fn damage_to_the_body_parts_is_reduced_but_the_head_and_neck_take_it_all() {
    assert_eq!(part_damage(HEAD, 10.0), 10.0);
    assert_eq!(part_damage(NECK, 10.0), 10.0);
    assert_eq!(part_damage(BODY, 10.0), 3.5);
    assert_eq!(part_damage(7, 10.0), 3.5);
    assert_eq!(part_damage(BODY, 0.5), 0.5 / 4.0 + 0.5);

    let mut g = end_game();
    let id = dragon(&mut g);
    assert_eq!(health(&g, id), 200.0);
    assert!(g.hurt_dragon(id, BODY, 8.0, HitSource::Player));
    assert_eq!(health(&g, id), 197.0);
    // The half-second invulnerability keeps only the excess of a second hit.
    assert!(g.hurt_dragon(id, HEAD, 10.0, HitSource::Player));
    assert_eq!(health(&g, id), 190.0);
    // A command-style hit only reports success.
    let before = health(&g, id);
    assert!(g.hurt_dragon(id, HEAD, 10.0, HitSource::Other));
    assert_eq!(health(&g, id), before);
    // The eight part ids follow the dragon's.
    assert_eq!(g.dragon_part_owner(id + 1), Some((id, 0)));
    assert_eq!(g.dragon_part_owner(id + 8), Some((id, 7)));
    assert_eq!(g.dragon_part_owner(id + 9), None);
    assert_eq!(g.dragon_part_boxes(id).map(|b| b.len()), Some(8));
}

#[test]
fn a_sitting_dragon_ignores_arrows_and_a_killing_blow_in_flight_starts_the_death() {
    let mut g = end_game();
    let id = dragon(&mut g);
    g.set_dragon_phase(id, Phase::SittingScanning);
    assert!(!g.hurt_dragon(id, HEAD, 10.0, HitSource::Arrow));
    assert_eq!(health(&g, id), 200.0);
    // More than a quarter of its health in one go makes it take off again.
    assert!(g.hurt_dragon(id, HEAD, 60.0, HitSource::Player));
    assert_eq!(g.dragon_phase_of(id), Some(Phase::Takeoff));

    g.set_dragon_phase(id, Phase::HoldingPattern);
    for _ in 0..20 {
        g.ticks += 1;
    }
    assert!(g.hurt_dragon(id, HEAD, 500.0, HitSource::Player));
    assert_eq!(health(&g, id), 1.0);
    assert_eq!(g.dragon_phase_of(id), Some(Phase::Dying));
    // A dying dragon takes no damage.
    assert!(!g.hurt_dragon(id, HEAD, 5.0, HitSource::Player));
}

#[test]
fn the_dragon_changes_phase_and_a_crystal_destroyed_by_a_player_makes_it_strafe() {
    let mut g = end_game();
    let c = loaded(&mut g, "hunter", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.change_dimension(
        i,
        Dimension::End,
        Position { x: 100.5, y: 49.0, z: 0.5 },
        Rotation::default(),
        true,
    );
    g.enter(Dimension::End);
    let id = dragon(&mut g);
    assert_eq!(g.dragon_phase_of(id), Some(Phase::HoldingPattern));
    for phase in [
        Phase::Takeoff,
        Phase::SittingFlaming,
        Phase::SittingScanning,
        Phase::LandingApproach,
        Phase::Landing,
    ] {
        g.set_dragon_phase(id, phase);
        assert_eq!(g.dragon_phase_of(id), Some(phase));
        assert_eq!(Phase::from_id(i32::from(phase.id())), phase);
    }
    g.set_dragon_phase(id, Phase::HoldingPattern);
    let crystal = g.spawn_crystal(Position { x: 5.5, y: 70.0, z: 5.5 }, true, None, false);
    assert!(g.hit_crystal(crystal, CrystalHit::Player(i)));
    assert_eq!(g.dragon_phase_of(id), Some(Phase::StrafePlayer));
}

#[test]
fn a_crystal_explodes_when_hit_but_only_vanishes_in_an_explosion() {
    let mut g = end_game();
    let a = g.spawn_crystal(Position { x: 20.5, y: 80.0, z: 20.5 }, true, None, false);
    let b = g.spawn_crystal(Position { x: 22.5, y: 80.0, z: 20.5 }, true, None, false);
    let keep = g.spawn_crystal(Position { x: 20.5, y: 80.0, z: 40.5 }, true, None, true);
    // Hit by something else: it explodes (power 6) and takes its neighbour with it.
    assert!(g.hit_crystal(a, CrystalHit::Other));
    assert!(!g.crystals.contains_key(&a));
    assert!(!g.crystals.contains_key(&b), "the explosion destroyed the neighbour");
    // An invulnerable crystal (the ritual's) cannot be hit.
    assert!(!g.hit_crystal(keep, CrystalHit::Player(0)));
    assert!(g.crystals.contains_key(&keep));
    // In an explosion a crystal just vanishes.
    let c = g.spawn_crystal(Position { x: 60.5, y: 80.0, z: 60.5 }, true, None, false);
    assert!(g.hit_crystal(c, CrystalHit::Explosion));
    assert!(g.crystals.is_empty() || g.crystals.len() == 1);
}

#[test]
fn a_crystal_heals_the_dragon_and_losing_it_hurts() {
    let mut g = end_game();
    let id = dragon(&mut g);
    let crystal = g.spawn_crystal(Position { x: 10.5, y: 100.0, z: 0.5 }, true, None, false);
    assert!(g.hurt_dragon(id, HEAD, 20.0, HitSource::Player));
    let hurt = health(&g, id);
    for _ in 0..400 {
        g.ticks += 1;
        g.tick_dragon(id);
    }
    assert!(health(&g, id) > hurt, "the beam heals the dragon");
    assert_eq!(
        g.mobs[&id].dragon.as_ref().and_then(|d| d.nearest_crystal),
        Some(crystal)
    );
    // Destroying the crystal it heals from costs it 10 health.
    let before = health(&g, id);
    g.ticks += 20;
    assert!(g.hit_crystal(crystal, CrystalHit::Explosion));
    assert_eq!(health(&g, id), before - 10.0);
}

#[test]
fn the_dragon_breaks_ordinary_blocks_but_not_the_immune_ones() {
    assert_eq!(dragon_breaks(BlockState::AIR, true), Breaks::Nothing);
    assert_eq!(dragon_breaks(block("minecraft:fire"), true), Breaks::Nothing);
    assert_eq!(dragon_breaks(block("minecraft:stone"), true), Breaks::Destroy);
    assert_eq!(dragon_breaks(block("minecraft:oak_log"), true), Breaks::Destroy);
    assert_eq!(dragon_breaks(block("minecraft:obsidian"), true), Breaks::Wall);
    assert_eq!(dragon_breaks(block("minecraft:bedrock"), true), Breaks::Wall);
    assert_eq!(dragon_breaks(block("minecraft:end_stone"), true), Breaks::Wall);
    // Without mob griefing everything solid is a wall.
    assert_eq!(dragon_breaks(block("minecraft:stone"), false), Breaks::Wall);
}

#[test]
fn killing_the_dragon_opens_the_portal_and_leaves_an_egg_and_a_gateway() {
    let mut g = end_game();
    g.end_fight = EndFight::from_data(Some(EndFightData {
        gateways: composter_world::end::shuffled_gateways(g.world.seed),
        needs_state_scanning: false,
        ..EndFightData::default()
    }));
    g.spawn_exit_portal(false);
    let origin = g.end_fight.exit_portal.expect("the podium has a location");
    assert!(
        !(-4..=4).any(|d| name_at(&g, BlockPos::new(origin.x + d, origin.y, origin.z)) == "minecraft:end_portal"),
        "the portal starts inactive"
    );
    let id = dragon(&mut g);
    let uuid = g.mobs[&id].uuid;
    let next_gateway = *g.end_fight.gateways.last().expect("a gateway is left");
    let [gx, gy, gz] = composter_world::end::gateway_position(next_gateway);
    for dx in -1..=1 {
        for dz in -1..=1 {
            let c = BlockPos::new(gx + 16 * dx, gy, gz + 16 * dz).chunk();
            assert!(g.chunks.ensure(c));
        }
    }
    g.set_dragon_phase(id, Phase::Dying);
    for _ in 0..199 {
        g.tick_dragon_death(id);
    }
    assert!(g.mobs.contains_key(&id), "the death animation lasts 200 ticks");
    g.tick_dragon_death(id);
    assert!(!g.mobs.contains_key(&id));
    assert!(g.end_fight.dragon_killed && g.end_fight.previously_killed);
    assert_eq!(g.end_fight.dragon_uuid, Some(uuid));
    assert_eq!(
        name_at(&g, BlockPos::new(origin.x + 1, origin.y, origin.z)),
        "minecraft:end_portal"
    );
    // The egg sits on top of the pillar, once.
    let egg = (origin.y..origin.y + 8)
        .filter(|&y| name_at(&g, BlockPos::new(0, y, 0)) == "minecraft:dragon_egg")
        .count();
    assert_eq!(egg, 1);
    // One gateway of the ring was opened.
    let [x, y, z] = composter_world::end::gateway_position(next_gateway);
    assert_eq!(name_at(&g, BlockPos::new(x, y, z)), "minecraft:end_gateway");
    assert_eq!(g.end_fight.gateways.len(), 19);
}

#[test]
fn a_gateway_leads_to_its_exit_and_the_search_picks_the_tallest_block() {
    let mut g = end_game();
    let gateway = BlockPos::new(96, 75, 0);
    let exit = BlockPos::new(30, 90, 30);
    g.chunks.ensure(exit.chunk());
    g.chunks.ensure(gateway.chunk());
    g.spawn_end_gateway(gateway, Some((exit, true)));
    assert_eq!(name_at(&g, gateway), "minecraft:end_gateway");
    let at = g.gateway_destination(gateway).expect("an exit");
    assert_eq!((at.x, at.y, at.z), (30.5, 90.0, 30.5));

    // Inexact exits stand on the tallest block nearby.
    let around = BlockPos::new(0, 70, 0);
    let stone = block("minecraft:stone");
    let found = tallest_block(
        &|p| (p.y <= 70 && p.x == 2 && p.z == 1).then_some(stone),
        around,
        5,
        false,
        0,
        100,
    );
    assert_eq!(found, BlockPos::new(2, 70, 1));
    let [dx, dz] = exit_direction(BlockPos::new(96, 75, 0));
    assert_eq!((dx, dz), (1.0, 0.0));
    assert_eq!(exit_direction(BlockPos::new(0, 75, 0)), [0.0, 0.0]);
}

#[test]
fn four_crystals_around_the_portal_start_the_respawn_ritual() {
    let mut g = end_game();
    g.spawn_exit_portal(true);
    let origin = g.end_fight.exit_portal.expect("location");
    g.end_fight.dragon_killed = true;
    let cell_y = f64::from(origin.y + 1);
    let spots = [(0, -3), (0, 3), (-3, 0), (3, 0)];
    for (n, (dx, dz)) in spots.into_iter().enumerate() {
        g.fight_try_respawn();
        assert_eq!(g.end_fight.respawn_stage, None, "{n} crystals are not enough");
        g.spawn_crystal(
            Position {
                x: f64::from(origin.x + dx) + 0.5,
                y: cell_y,
                z: f64::from(origin.z + dz) + 0.5,
            },
            false,
            None,
            false,
        );
    }
    g.fight_try_respawn();
    assert_eq!(g.end_fight.respawn_stage, Some(RespawnStage::Start));
    assert_eq!(g.end_fight.respawn_crystals.len(), 4);
    assert!(
        podium_blocks(origin, false)
            .values()
            .all(|s| blocks::name(*s) != Some("minecraft:end_portal")),
        "an inactive podium has no portal"
    );
    // Breaking one of the crystals aborts the ritual.
    let uuid = g.end_fight.respawn_crystals[0];
    let id = g.crystal_by_uuid(uuid).expect("crystal");
    assert!(g.hit_crystal(id, CrystalHit::Explosion));
    assert_eq!(g.end_fight.respawn_stage, None);
}

#[test]
fn the_fight_state_survives_a_save() {
    let data = EndFightData {
        needs_state_scanning: false,
        dragon_killed: true,
        previously_killed: true,
        respawn_stage: Some("summoning_pillars".to_string()),
        respawn_time: 77,
        dragon_uuid: Some(fresh_uuid()),
        exit_portal_location: Some([0, 62, 0]),
        gateways: vec![3, 1, 4],
        respawn_crystals: vec![fresh_uuid(), fresh_uuid()],
    };
    let fight = EndFight::from_data(Some(data.clone()));
    assert_eq!(fight.respawn_stage, Some(RespawnStage::SummoningPillars));
    assert_eq!(fight.to_data(), data);
    // A world without a saved fight starts a new one.
    let fresh = EndFight::from_data(None);
    assert!(fresh.needs_state_scanning && !fresh.dragon_killed);
}

#[test]
fn a_player_in_the_end_gets_the_boss_bar_and_the_dragon_appears() {
    let mut g = game(2, 2);
    let mut c = loaded(&mut g, "challenger", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    let i = index_of(&g, &c);
    g.change_dimension(
        i,
        Dimension::End,
        Position { x: 100.5, y: 49.0, z: 0.5 },
        Rotation::default(),
        true,
    );
    c.drain();
    let mut bar = None;
    for _ in 0..400 {
        step(&mut g);
        for u in c.drain() {
            if let ViewUpdate::BossBar { update: BossBarUpdate::Add { name, progress, .. }, .. } = u {
                bar = Some((name, progress));
            }
        }
        if bar.is_some() {
            break;
        }
    }
    let (name, progress) = bar.expect("the boss bar is shown");
    assert_eq!(name, "Ender Dragon");
    assert_eq!(progress, 1.0);
    let mut found = false;
    for _ in 0..600 {
        g.enter(Dimension::End);
        found = g.mobs.values().any(|m| m.dragon.is_some()) && g.crystals.len() >= 10;
        if found {
            break;
        }
        step(&mut g);
    }
    assert!(found, "the dragon and the ten spike crystals appear");
}

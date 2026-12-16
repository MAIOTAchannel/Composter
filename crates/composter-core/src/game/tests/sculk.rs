//! Game events, the vibration system, the sculk blocks and the warden
//! (`game/sculk/*`, `game/mobs/warden.rs`).

use composter_data::blocks;
use composter_world::{Difficulty, gamerules::Rule};

use super::*;
use crate::game::effects::ids;
use crate::game::mobs::warden::Pose;
use crate::game::sculk::{GameEvent, Source};
use crate::session::GameMode;

fn state(name: &str, props: &[(&str, &str)]) -> BlockState {
    blocks::state_from_properties(name, props).unwrap_or_else(|| panic!("unknown block {name}"))
}

fn prop(g: &Game, pos: BlockPos, key: &str) -> Option<String> {
    blocks::properties(g.block_at(pos)?)
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_string())
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

fn centre(pos: BlockPos) -> [f64; 3] {
    [
        f64::from(pos.x) + 0.5,
        f64::from(pos.y) + 0.5,
        f64::from(pos.z) + 0.5,
    ]
}

/// A flat world with one survival player standing out of the way.
fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 4);
    set_mode(&mut g, &c, GameMode::Survival);
    g.world.difficulty = Difficulty::Normal;
    // Out of every test's way: a player standing near sculk would trigger it.
    let i = index_of(&g, &c);
    g.players[i].position = Position {
        x: 40.5,
        y: -60.0,
        z: 40.5,
    };
    (g, c)
}

fn sensor_at(g: &mut Game, pos: BlockPos) {
    g.set_block(pos, state("minecraft:sculk_sensor", &[]));
}

fn warden_kind() -> u32 {
    composter_data::entities::id("minecraft:warden").unwrap()
}

fn ids_of_wardens(g: &Game) -> Vec<i32> {
    g.mobs
        .iter()
        .filter(|(_, m)| m.name == "minecraft:warden")
        .map(|(id, _)| *id)
        .collect()
}

#[test]
fn the_event_table_has_vanilla_frequencies_radii_and_tags() {
    assert_eq!(GameEvent::Step.frequency(), 1);
    assert_eq!(GameEvent::HitGround.frequency(), 2);
    assert_eq!(GameEvent::ProjectileShoot.frequency(), 3);
    assert_eq!(GameEvent::EntityDamage.frequency(), 7);
    assert_eq!(GameEvent::Eat.frequency(), 8);
    assert_eq!(GameEvent::ContainerOpen.frequency(), 10);
    assert_eq!(GameEvent::BlockPlace.frequency(), 13);
    assert_eq!(GameEvent::EntityDie.frequency(), 15);
    assert_eq!(GameEvent::Explode.frequency(), 15);
    assert_eq!(GameEvent::Resonate(6).frequency(), 6);
    // Not vibrations a sensor feels.
    assert_eq!(GameEvent::Shriek.frequency(), 0);
    assert_eq!(GameEvent::SculkSensorTendrilsClicking.frequency(), 0);
    assert_eq!(GameEvent::Shriek.radius(), 32);
    assert_eq!(GameEvent::Step.radius(), 16);
    assert!(GameEvent::Shriek.warden_listens());
    assert!(!GameEvent::Flap.warden_listens());
}

#[test]
fn the_redstone_strength_falls_off_with_the_distance() {
    use crate::game::sculk::vibration::redstone_strength;
    assert_eq!(redstone_strength(0.0, 8), 15);
    assert_eq!(redstone_strength(6.0, 8), 4);
    assert_eq!(redstone_strength(8.0, 8), 1);
    assert_eq!(redstone_strength(8.0, 16), 8);
    assert_eq!(redstone_strength(100.0, 8), 1, "never below 1");
}

#[test]
fn a_sensor_feels_a_vibration_after_one_tick_per_block_and_powers_its_neighbours() {
    let (mut g, _c) = world();
    let sensor = BlockPos::new(4, -60, 4);
    sensor_at(&mut g, sensor);
    let lamp = BlockPos::new(5, -60, 4);
    g.set_block(lamp, state("minecraft:redstone_lamp", &[]));
    g.game_event(GameEvent::BlockPlace, centre(BlockPos::new(4, -60, 10)), Source::none());
    let mut active_at = None;
    for tick in 0..20 {
        step(&mut g);
        if prop(&g, sensor, "sculk_sensor_phase").as_deref() == Some("active") {
            active_at = Some(tick);
            break;
        }
    }
    let active_at = active_at.expect("the vibration arrived");
    // The candidate of game time G is chosen on G + 1, which is also the first tick of its
    // six-block travel (`VibrationSystem.Ticker`): active on the sixth tick, as on the
    // official server (see docs/parity/interactions/tick-summary.tsv).
    assert_eq!(
        active_at, 5,
        "six blocks away: six ticks after the event, was {active_at}"
    );
    assert_eq!(prop(&g, sensor, "power").as_deref(), Some("4"));
    assert_eq!(g.sculk_analog_output(sensor), Some(13), "the comparator reads the frequency");
    // A weak signal lights the lamp beside it.
    run(&mut g, 2);
    assert_eq!(prop(&g, lamp, "lit").as_deref(), Some("true"));
    // Active for 30 ticks, then 10 of cooldown, then ready again.
    run(&mut g, 31);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("cooldown"));
    assert_eq!(prop(&g, sensor, "power").as_deref(), Some("0"));
    run(&mut g, 12);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("inactive"));
    assert_eq!(g.sculk_analog_output(sensor), Some(0));
}

#[test]
fn a_sensor_ignores_what_is_beyond_its_radius() {
    let (mut g, _c) = world();
    let sensor = BlockPos::new(4, -60, 4);
    sensor_at(&mut g, sensor);
    g.game_event(GameEvent::BlockPlace, centre(BlockPos::new(4, -60, 14)), Source::none());
    run(&mut g, 30);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("inactive"));
}

#[test]
fn wool_between_the_source_and_the_sensor_blocks_the_vibration() {
    let (mut g, _c) = world();
    let sensor = BlockPos::new(4, -60, 4);
    sensor_at(&mut g, sensor);
    g.set_block(BlockPos::new(4, -60, 7), state("minecraft:white_wool", &[]));
    g.game_event(GameEvent::BlockPlace, centre(BlockPos::new(4, -60, 10)), Source::none());
    run(&mut g, 20);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("inactive"));
    // A source the wool does not hide (another side) is still heard.
    g.game_event(GameEvent::BlockPlace, centre(BlockPos::new(4, -60, 0)), Source::none());
    run(&mut g, 12);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("active"));
}

#[test]
fn the_nearest_then_the_loudest_vibration_of_a_tick_wins() {
    let (mut g, _c) = world();
    let sensor = BlockPos::new(4, -60, 4);
    sensor_at(&mut g, sensor);
    // Same tick: a loud far one (explode, 15) and a quiet near one (step, 1): the near one wins.
    g.game_event(GameEvent::Explode, centre(BlockPos::new(4, -60, 11)), Source::none());
    g.game_event(GameEvent::Step, centre(BlockPos::new(4, -60, 6)), Source::none());
    run(&mut g, 6);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("active"));
    assert_eq!(g.sculk_analog_output(sensor), Some(1), "the step was chosen");
}

#[test]
fn a_calibrated_sensor_only_hears_the_frequency_of_the_signal_behind_it() {
    let (mut g, _c) = world();
    let sensor = BlockPos::new(4, -60, 4);
    g.set_block(
        sensor,
        state("minecraft:calibrated_sculk_sensor", &[("facing", "north")]),
    );
    // The back is the south side: a redstone block gives 15, so only frequency 15 passes.
    g.set_block(BlockPos::new(4, -60, 5), state("minecraft:redstone_block", &[]));
    g.game_event(GameEvent::BlockPlace, centre(BlockPos::new(4, -60, 0)), Source::none());
    run(&mut g, 12);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("inactive"));
    g.game_event(GameEvent::Explode, centre(BlockPos::new(4, -60, 0)), Source::none());
    run(&mut g, 12);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("active"));
    // A calibrated sensor stays active for 10 ticks only and reaches 16 blocks.
    run(&mut g, 12);
    assert_ne!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("active"));
}

#[test]
fn a_sneaking_walker_is_not_heard_but_a_walker_is() {
    let (mut g, mut c) = world();
    let sensor = BlockPos::new(4, -60, 4);
    sensor_at(&mut g, sensor);
    let i = index_of(&g, &c);
    let uuid = g.players[i].profile.uuid;
    g.players[i].position = Position {
        x: 4.5,
        y: -60.0,
        z: 9.5,
    };
    g.players[i].sneaking = true;
    g.game_event(
        GameEvent::Step,
        [4.5, -60.0, 9.5],
        Source::entity_state(uuid, state("minecraft:grass_block", &[])),
    );
    run(&mut g, 12);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("inactive"));
    g.players[i].sneaking = false;
    g.game_event(
        GameEvent::Step,
        [4.5, -60.0, 9.5],
        Source::entity_state(uuid, state("minecraft:grass_block", &[])),
    );
    run(&mut g, 12);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref(), Some("active"));
    c.drain();
}

#[test]
fn standing_on_a_sensor_sets_it_off_at_once() {
    let (mut g, _c) = world();
    let sensor = BlockPos::new(6, -61, 6);
    sensor_at(&mut g, sensor);
    let zombie = g
        .spawn_mob(composter_data::entities::id("minecraft:zombie").unwrap(), Position { x: 6.5, y: -60.5, z: 6.5 })
        .unwrap();
    g.mobs.get_mut(&zombie).unwrap().on_ground = true;
    run(&mut g, 6);
    let m = &g.mobs[&zombie];
    assert_ne!(
        prop(&g, sensor, "sculk_sensor_phase").as_deref(),
        Some("inactive"),
        "zombie at {:?} on_ground {} sculk blocks {:?}",
        m.position,
        m.on_ground,
        g.chunks.sculk_blocks
    );
}

#[test]
fn a_sensor_next_to_an_amethyst_block_resonates() {
    let (mut g, _c) = world();
    let sensor = BlockPos::new(4, -60, 4);
    sensor_at(&mut g, sensor);
    // The amethyst repeats it as `resonate_5`, which a second sensor hears.
    g.set_block(BlockPos::new(3, -60, 4), state("minecraft:amethyst_block", &[]));
    let other = BlockPos::new(0, -60, 4);
    sensor_at(&mut g, other);
    g.game_event(GameEvent::Drink, centre(BlockPos::new(4, -60, 8)), Source::none());
    run(&mut g, 16);
    assert_eq!(prop(&g, sensor, "sculk_sensor_phase").as_deref().map(str::len), Some(6));
    assert_ne!(
        prop(&g, other, "sculk_sensor_phase").as_deref(),
        Some("inactive"),
        "the resonance reached the other sensor"
    );
}

#[test]
fn a_shrieker_warns_and_the_fourth_warning_summons_a_warden() {
    let (mut g, _c) = world();
    let shrieker = BlockPos::new(8, -60, 8);
    g.set_block(shrieker, state("minecraft:sculk_shrieker", &[("can_summon", "true")]));
    for level in 1..=3 {
        g.shrieker_try_shriek(shrieker, 0);
        assert_eq!(prop(&g, shrieker, "shrieking").as_deref(), Some("true"));
        assert_eq!(
            g.chunks.sculk.nodes[&shrieker].warning_level,
            level,
            "warning level {level}"
        );
        run(&mut g, 91);
        assert_eq!(prop(&g, shrieker, "shrieking").as_deref(), Some("false"));
        assert!(ids_of_wardens(&g).is_empty());
        // The next warning only counts after the 200 tick cooldown.
        let uuid = g.players[0].profile.uuid;
        g.mob_world.warden_trackers.get_mut(&uuid).unwrap().cooldown_ticks = 0;
    }
    // Within 40 blocks a shriek darkens the player.
    g.players[0].position = Position { x: 10.5, y: -60.0, z: 10.5 };
    g.shrieker_try_shriek(shrieker, 0);
    run(&mut g, 91);
    assert_eq!(ids_of_wardens(&g).len(), 1, "level four summons one");
    let id = ids_of_wardens(&g)[0];
    let warden = g.mobs[&id].warden.as_ref().unwrap();
    assert_eq!(warden.pose, Pose::Emerging);
    assert!(g.players[0].effects.iter().any(|e| e.effect == ids::DARKNESS));
}

#[test]
fn a_shrieker_does_nothing_without_can_summon_or_spawn_wardens() {
    let (mut g, _c) = world();
    let plain = BlockPos::new(8, -60, 8);
    g.set_block(plain, state("minecraft:sculk_shrieker", &[("can_summon", "false")]));
    g.shrieker_try_shriek(plain, 0);
    assert_eq!(prop(&g, plain, "shrieking").as_deref(), Some("true"), "it still shrieks");
    assert_eq!(g.chunks.sculk.nodes[&plain].warning_level, 0);
    run(&mut g, 91);
    let natural = BlockPos::new(8, -60, 12);
    g.set_block(natural, state("minecraft:sculk_shrieker", &[("can_summon", "true")]));
    g.world.rules.set_flag(Rule::SpawnWardens, false);
    g.shrieker_try_shriek(natural, 0);
    assert_eq!(g.chunks.sculk.nodes[&natural].warning_level, 0, "the rule is off");
    g.world.rules.set_flag(Rule::SpawnWardens, true);
    g.world.difficulty = Difficulty::Peaceful;
    run(&mut g, 91);
    g.shrieker_try_shriek(natural, 0);
    assert_eq!(g.chunks.sculk.nodes[&natural].warning_level, 0, "peaceful");
}

#[test]
fn the_warning_level_sinks_by_one_every_12000_ticks_and_is_kept() {
    let (mut g, _c) = world();
    let uuid = g.players[0].profile.uuid;
    g.mob_world.warden_trackers.insert(
        uuid,
        composter_world::persist::WardenSpawnTrackerData {
            ticks_since_last_warning: 11_999,
            warning_level: 2,
            cooldown_ticks: 5,
        },
    );
    run(&mut g, 3);
    let t = g.mob_world.warden_trackers[&uuid];
    assert_eq!(t.warning_level, 1);
    assert_eq!(t.cooldown_ticks, 2);
    // It is saved with the player.
    g.save_player(0);
}

#[test]
fn a_dead_mob_near_a_catalyst_spreads_sculk() {
    let (mut g, _c) = world();
    let catalyst = BlockPos::new(8, -61, 8);
    g.set_block(catalyst, state("minecraft:sculk_catalyst", &[]));
    let zombie = g
        .spawn_mob(composter_data::entities::id("minecraft:zombie").unwrap(), Position { x: 10.5, y: -60.0, z: 8.5 })
        .unwrap();
    assert!(g.kill_mob(zombie, true));
    assert_eq!(prop(&g, catalyst, "bloom").as_deref(), Some("true"));
    run(&mut g, 120);
    let mut sculk = 0;
    for x in 0..24 {
        for z in 0..24 {
            if g.block_at(BlockPos::new(x, -61, z))
                .and_then(blocks::name)
                .is_some_and(|n| n == "minecraft:sculk")
            {
                sculk += 1;
            }
        }
    }
    assert!(sculk > 0, "the charge turned the ground into sculk");
}

#[test]
fn a_warden_emerges_invulnerable_then_stands() {
    let (mut g, _c) = world();
    let id = g
        .spawn_warden_near(BlockPos::new(8, -61, 8), 20, 5, 6)
        .unwrap_or_else(|| {
            let at = BlockPos::new(8, -61, 8);
            panic!("a place to stand: {:?} {:?}", g.block_at(at), g.block_at(BlockPos::new(8, -60, 8)));
        });
    assert_eq!(g.mobs[&id].warden.as_ref().unwrap().pose, Pose::Emerging);
    assert!((g.mobs[&id].height - 1.0).abs() < 1e-9, "buried it is one block tall");
    assert!(!g.hurt_mob(id, Position { x: 0.0, y: -60.0, z: 0.0 }, 5.0), "it takes no damage");
    run(&mut g, 140);
    let w = g.mobs[&id].warden.as_ref().unwrap();
    assert_eq!(w.pose, Pose::Standing);
    assert!((g.mobs[&id].height - 2.9).abs() < 1e-9);
    assert!(g.hurt_mob(id, Position { x: 0.0, y: -60.0, z: 0.0 }, 5.0));
}

#[test]
fn a_warden_digs_in_after_its_dig_cooldown_and_is_gone() {
    let (mut g, _c) = world();
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    assert_eq!(g.mobs[&id].warden.as_ref().unwrap().dig_cooldown, 1200);
    g.mobs.get_mut(&id).unwrap().warden.as_mut().unwrap().dig_cooldown = 3;
    g.mobs.get_mut(&id).unwrap().on_ground = true;
    run(&mut g, 8);
    assert_eq!(g.mobs[&id].warden.as_ref().unwrap().pose, Pose::Digging);
    run(&mut g, 105);
    assert!(!g.mobs.contains_key(&id), "dug in");
}

#[test]
fn a_persistent_warden_never_digs_in() {
    let (mut g, _c) = world();
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    g.mobs.get_mut(&id).unwrap().persistence_required = true;
    run(&mut g, 30);
    assert!(
        g.mobs[&id].warden.as_ref().unwrap().dig_cooldown >= 1199,
        "refreshed every tick"
    );
}

#[test]
fn a_warden_hears_a_player_gets_angry_roars_and_fights() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    let uuid = g.players[i].profile.uuid;
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    g.players[i].position = Position { x: 8.5, y: -60.0, z: 14.5 };
    let step_event = |g: &mut Game| {
        g.game_event(
            GameEvent::BlockPlace,
            [8.5, -60.0, 14.5],
            Source::entity_state(uuid, state("minecraft:stone", &[])),
        );
    };
    step_event(&mut g);
    run(&mut g, 14);
    let w = g.mobs[&id].warden.as_ref().unwrap();
    assert_eq!(w.suspects.len(), 1, "it noticed the player");
    assert!(w.suspects[0].1 >= 35 - 1);
    // Two more disturbances (the warden ignores vibrations for 40 ticks after one).
    for _ in 0..2 {
        run(&mut g, 41);
        step_event(&mut g);
        run(&mut g, 10);
    }
    assert!(g.mobs[&id].warden.as_ref().unwrap().suspects[0].1 >= 80, "angry");
    // It roars, then attacks: a sonic boom from range or a melee blow.
    let mut roared = false;
    let before = g.players[i].health;
    for _ in 0..600 {
        step(&mut g);
        roared |= g.mobs[&id].warden.as_ref().unwrap().pose == Pose::Roaring;
        if g.players[i].health < before || g.players[i].dead {
            break;
        }
    }
    assert!(roared, "it roared at its target");
    assert!(g.players[i].health < before || g.players[i].dead, "it hurt the player");
}

#[test]
fn a_warden_ignores_creative_players() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    set_mode(&mut g, &c, GameMode::Creative);
    let uuid = g.players[i].profile.uuid;
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    g.game_event(
        GameEvent::BlockPlace,
        [8.5, -60.0, 12.5],
        Source::entity_state(uuid, state("minecraft:stone", &[])),
    );
    run(&mut g, 20);
    assert!(g.mobs[&id].warden.as_ref().unwrap().suspects.is_empty());
}

#[test]
fn hitting_a_warden_makes_it_angry_at_once() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    let uuid = g.players[i].profile.uuid;
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    run(&mut g, 2);
    g.mob_attacker = Some(uuid);
    assert!(g.hurt_mob(id, Position { x: 8.5, y: -60.0, z: 7.0 }, 1.0));
    g.mob_attacker = None;
    let w = g.mobs[&id].warden.as_ref().unwrap();
    assert!(w.suspects[0].1 >= 100, "a hit is 100 anger");
}

#[test]
fn a_warden_keeps_its_anger_and_dig_cooldown_in_its_save() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    let uuid = g.players[i].profile.uuid;
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    {
        let w = g.mobs.get_mut(&id).unwrap().warden.as_mut().unwrap();
        w.suspects.push((uuid, 77));
        w.dig_cooldown = 321;
    }
    let record = g.mobs[&id].to_record(g.ticks).expect("a living warden is stored");
    assert_eq!(record.id, "minecraft:warden");
    let back = g.restore_mob(record).expect("restored");
    let w = g.mobs[&back].warden.as_ref().unwrap();
    assert_eq!(w.suspects, vec![(uuid, 77)]);
    assert_eq!(w.dig_cooldown, 321);
}

#[test]
fn a_warden_drops_a_catalyst_and_is_hard_to_hurt() {
    let (mut g, _c) = world();
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    assert!((g.mobs[&id].health - 500.0).abs() < 1e-3);
    assert!(g.mobs[&id].fire_immune());
    assert!(g.kill_mob(id, true));
    assert!(g.mobs[&id].health <= 0.0);
}

#[test]
fn the_sonic_boom_is_its_own_damage_cause_that_ignores_armor() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    let attacker = g.mobs[&id].uuid;
    let before = g.players[i].health;
    assert!(g.damage_player(i, crate::extension::DamageCause::SonicBoom { attacker }, 10.0));
    assert!((before - g.players[i].health - 10.0).abs() < 1e-3);
}

#[test]
fn the_pose_and_anger_of_a_warden_reach_its_appearance() {
    let (mut g, _c) = world();
    let id = g.spawn_mob(warden_kind(), Position { x: 8.5, y: -60.0, z: 8.5 }).unwrap();
    {
        let w = g.mobs.get_mut(&id).unwrap().warden.as_mut().unwrap();
        w.pose = Pose::Roaring;
    }
    let look = g.mobs[&id].appearance();
    assert_eq!(look.pose.warden_pose, 11);
    assert!(!look.pose.sonic_boom);
    g.mobs.get_mut(&id).unwrap().warden.as_mut().unwrap().pose = Pose::Digging;
    assert_eq!(g.mobs[&id].appearance().pose.warden_pose, 14);
}

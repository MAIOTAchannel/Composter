//! Raids, raiders, pillager patrols and the omen effects (`mobs/raids.rs`, `mobs/patrols.rs`).

use composter_data::blocks;
use composter_world::{Difficulty, EffectInstance};

use super::*;
use crate::game::effects::{Target, ids};
use crate::game::mobs::raids::{self, Raids};
use crate::session::{BossBarUpdate, GameMode};

const BELL: BlockPos = BlockPos::new(3, -60, 0);

fn kind(name: &str) -> u32 {
    composter_data::entities::id(name).unwrap()
}

fn run(g: &mut Game, ticks: usize) {
    for _ in 0..ticks {
        step(g);
    }
}

/// A flat world with a bell (a village point of interest) and a creative player.
fn village() -> (Game, Client) {
    let mut g = game(2, 4);
    let mut c = loaded(&mut g, "hero", 4);
    set_mode(&mut g, &c, GameMode::Creative);
    g.world.difficulty = Difficulty::Normal;
    g.set_block(
        BELL,
        blocks::state_from_properties(
            "minecraft:bell",
            &[("attachment", "floor"), ("facing", "north"), ("powered", "false")],
        )
        .unwrap(),
    );
    c.drain();
    (g, c)
}

fn raiders(g: &Game) -> Vec<i32> {
    g.mobs
        .iter()
        .filter(|(_, m)| m.beh.raid_id.is_some() && m.alive())
        .map(|(&id, _)| id)
        .collect()
}

fn kill_all(g: &mut Game, killer: Uuid) {
    for id in raiders(g) {
        g.mob_attacker = Some(killer);
        g.kill_mob(id, true);
        g.mob_attacker = None;
    }
}

#[test]
fn the_groups_per_difficulty_and_the_wave_tables_follow_the_raid_class() {
    assert_eq!(raids::groups_for(Difficulty::Peaceful), 0);
    assert_eq!(raids::groups_for(Difficulty::Easy), 3);
    assert_eq!(raids::groups_for(Difficulty::Normal), 5);
    assert_eq!(raids::groups_for(Difficulty::Hard), 7);
}

#[test]
fn the_first_wave_spawns_after_the_countdown_with_a_leader_and_a_boss_bar() {
    let (mut g, mut c) = village();
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    run(&mut g, 310);
    let raid = &g.mob_world.raids.map[&id];
    assert!(raid.started);
    assert_eq!(raid.groups_spawned, 1);
    assert!(raid.total_health > 0.0);
    let members = raiders(&g);
    // Normal, wave 1: four pillagers and a one in two bonus pillager.
    let pillagers = members
        .iter()
        .filter(|id| g.mobs[*id].name() == "minecraft:pillager")
        .count();
    assert!((4..=5).contains(&pillagers), "{pillagers}");
    let leaders: Vec<_> = members.iter().filter(|id| g.mobs[*id].beh.patrol_leader).collect();
    assert_eq!(leaders.len(), 1);
    assert_eq!(g.mobs[leaders[0]].equipment("head"), Some("minecraft:white_banner"));
    assert!(members.iter().all(|id| g.mobs[id].beh.wave == 1));
    // The player in the village got the bar (red, ten notches) and its progress.
    let updates = c.drain();
    let added = updates.iter().any(|u| {
        matches!(u, ViewUpdate::BossBar { update: BossBarUpdate::Add { name, .. }, .. } if name == "Raid")
    });
    assert!(added);
}

#[test]
fn killing_every_wave_makes_the_killers_heroes_of_the_village() {
    let (mut g, _c) = village();
    let uuid = g.players[0].profile.uuid;
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    let mut victory = false;
    for _ in 0..6000 {
        step(&mut g);
        kill_all(&mut g, uuid);
        if g.mob_world.raids.map.get(&id).is_some_and(|r| r.status == raids::RaidStatus::Victory) {
            victory = true;
            break;
        }
    }
    assert!(victory, "the raid was won");
    assert_eq!(g.mob_world.raids.map[&id].groups_spawned, 5);
    let hero = g.players[0]
        .effects
        .iter()
        .find(|e| e.effect == ids::HERO_OF_THE_VILLAGE)
        .expect("hero of the village");
    assert_eq!(hero.duration, 48_000);
    assert_eq!(hero.amplifier, 0);
}

#[test]
fn a_hard_raid_has_seven_waves_and_a_bonus_wave_with_a_high_omen_level() {
    let (mut g, mut c) = village();
    g.world.difficulty = Difficulty::Hard;
    let uuid = g.players[0].profile.uuid;
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 3);
    let mut waves = 0;
    for _ in 0..12_000 {
        step(&mut g);
        // The client of the test is slow: keep its queue from overflowing and dropping it.
        c.drain();
        if let Some(r) = g.mob_world.raids.map.get(&id) {
            waves = waves.max(r.groups_spawned);
        }
        kill_all(&mut g, uuid);
        if g.mob_world.raids.map.get(&id).is_some_and(|r| r.is_over()) {
            break;
        }
    }
    assert_eq!(waves, 8, "seven waves and the bonus wave");
    let hero = g.players[0]
        .effects
        .iter()
        .find(|e| e.effect == ids::HERO_OF_THE_VILLAGE)
        .expect("hero");
    assert_eq!(hero.amplifier, 2, "omen level 3 gives amplifier 2");
}

#[test]
fn the_last_normal_wave_sends_a_pillager_riding_each_ravager() {
    let (mut g, _c) = village();
    let uuid = g.players[0].profile.uuid;
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    let mut seen = false;
    for _ in 0..6000 {
        step(&mut g);
        let wave5 = g.mob_world.raids.map.get(&id).is_some_and(|r| r.groups_spawned == 5);
        if wave5 && !seen {
            let ravager = raiders(&g)
                .into_iter()
                .find(|i| g.mobs[i].name() == "minecraft:ravager")
                .expect("a ravager in wave 5");
            let riders = g.rides.riders(ravager).to_vec();
            assert_eq!(riders.len(), 1);
            assert_eq!(g.mobs[&riders[0]].name(), "minecraft:pillager");
            seen = true;
        }
        kill_all(&mut g, uuid);
        if g.mob_world.raids.map.get(&id).is_none_or(|r| r.is_over()) {
            break;
        }
    }
    assert!(seen);
}

#[test]
fn peaceful_difficulty_or_the_raids_rule_stops_a_raid() {
    let (mut g, _c) = village();
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    g.world.difficulty = Difficulty::Peaceful;
    run(&mut g, 2);
    assert!(!g.mob_world.raids.map.contains_key(&id));

    g.world.difficulty = Difficulty::Normal;
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    g.world.rules.set_flag(composter_world::gamerules::Rule::Raids, false);
    run(&mut g, 2);
    assert!(!g.mob_world.raids.map.contains_key(&id));
}

#[test]
fn a_raid_without_a_village_stops_before_its_first_wave() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 4);
    g.world.difficulty = Difficulty::Normal;
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    run(&mut g, 2);
    assert!(!g.mob_world.raids.map.contains_key(&id));
}

#[test]
fn ominous_bottle_consumes_the_stored_level_without_rerolling_it() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 4);
    let mut bottle = ItemStack::new(composter_data::items::id("minecraft:ominous_bottle").unwrap(), 1);
    for level in 0..=4 {
        if level > 0 {
            assert!(crate::potion::set_ominous_amplifier(&mut bottle, level));
        }
        g.apply_consumed(0, &bottle);
        let effect = g.players[0].effects.iter().find(|e| e.effect == ids::BAD_OMEN).unwrap();
        assert_eq!((effect.amplifier, effect.duration), (level, 120_000));
        assert!(!effect.show_particles && effect.show_icon && !effect.ambient);
        g.clear_effects(Target::Player(0));
    }
    assert!(!crate::potion::set_ominous_amplifier(&mut bottle, 5));
    assert_eq!(crate::potion::ominous_amplifier(&bottle), Some(4));
}

#[test]
fn bad_omen_in_a_village_becomes_raid_omen_and_then_a_raid() {
    let (mut g, _c) = village();
    g.add_effect(
        Target::Player(0),
        EffectInstance::new(ids::BAD_OMEN, 120_000, 1),
    );
    run(&mut g, 25);
    let effects = g.players[0].effects.clone();
    assert!(!effects.iter().any(|e| e.effect == ids::BAD_OMEN), "{effects:?}");
    let omen = effects.iter().find(|e| e.effect == ids::RAID_OMEN).expect("raid omen");
    assert_eq!(omen.amplifier, 1);
    assert!(omen.duration <= 600);
    assert!(g.mob_world.raids.omen_pos.contains_key(&g.players[0].profile.uuid));
    assert!(g.mob_world.raids.map.is_empty());
    // Its last tick starts the raid, one omen level per amplifier step.
    g.players[0]
        .effects
        .iter_mut()
        .find(|e| e.effect == ids::RAID_OMEN)
        .unwrap()
        .duration = 2;
    run(&mut g, 3);
    assert_eq!(g.mob_world.raids.map.len(), 1);
    let raid = g.mob_world.raids.map.values().next().unwrap();
    assert_eq!(raid.raid_omen_level, 2);
    assert!(!g.players[0].effects.iter().any(|e| e.effect == ids::RAID_OMEN));
}

#[test]
fn bad_omen_outside_a_village_stays_and_a_second_omen_extends_the_raid() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 4);
    g.world.difficulty = Difficulty::Normal;
    g.add_effect(
        Target::Player(0),
        EffectInstance::new(ids::BAD_OMEN, 120_000, 0),
    );
    run(&mut g, 45);
    assert!(g.players[0].effects.iter().any(|e| e.effect == ids::BAD_OMEN));
    assert!(!g.players[0].effects.iter().any(|e| e.effect == ids::RAID_OMEN));

    let (mut g, _c) = village();
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 2);
    g.create_or_extend_raid(0, BlockPos::new(1, -60, 1), 1);
    assert_eq!(g.mob_world.raids.map.len(), 1, "joined the raid in range");
    assert_eq!(g.mob_world.raids.map[&id].raid_omen_level, 4);
}

#[test]
fn the_raid_state_and_raider_fields_survive_a_save() {
    let (mut g, _c) = village();
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 2);
    {
        let raid = g.mob_world.raids.map.get_mut(&id).unwrap();
        raid.started = true;
        raid.groups_spawned = 2;
        raid.total_health = 99.5;
        raid.heroes.push(Uuid::from_u128(5));
    }
    let data = g.mob_world.raids.to_data();
    let back = Raids::from_data(&data, &mut g.rng);
    assert_eq!(back.to_data(), data);
    assert_eq!(back.map[&id].raid_omen_level, 2);
    assert_eq!(back.map[&id].heroes, vec![Uuid::from_u128(5)]);

    // A raider writes its wave, raid id and patrol and reads them back.
    let raider = g
        .spawn_mob(kind("minecraft:vindicator"), Position { x: 1.5, y: -60.0, z: 1.5 })
        .unwrap();
    {
        let m = g.mobs.get_mut(&raider).unwrap();
        m.beh.raid_id = Some(id);
        m.beh.wave = 2;
        m.beh.can_join_raid = true;
        m.beh.patrol_leader = true;
        m.beh.patrolling = true;
        m.beh.patrol_target = Some([10, -60, -20]);
    }
    let record = g.mobs[&raider].to_record(g.ticks).unwrap();
    g.mobs.remove(&raider);
    let restored = g.restore_mob(record).unwrap();
    let b = &g.mobs[&restored].beh;
    assert_eq!(b.raid_id, Some(id));
    assert_eq!(b.wave, 2);
    assert!(b.can_join_raid && b.patrol_leader && b.patrolling);
    assert_eq!(b.patrol_target, Some([10, -60, -20]));
}

#[test]
fn a_captain_pillager_outside_a_raid_drops_an_ominous_bottle() {
    let (mut g, _c) = village();
    let pillager = g
        .spawn_mob(kind("minecraft:pillager"), Position { x: 40.5, y: -60.0, z: 40.5 })
        .unwrap();
    {
        let m = g.mobs.get_mut(&pillager).unwrap();
        m.beh.patrol_leader = true;
        m.set_equipment("head", "minecraft:white_banner");
    }
    let bottle = composter_data::items::id("minecraft:ominous_bottle").unwrap();
    let before = g.items.values().filter(|i| i.stack.item == bottle).count();
    g.kill_mob(pillager, true);
    let after = g.items.values().filter(|i| i.stack.item == bottle).count();
    assert_eq!(after, before + 1);
}

#[test]
fn raiders_walk_to_the_village_when_no_player_is_near() {
    let (mut g, _c) = village();
    let id = g.start_raid_for_test(BlockPos::new(0, -60, 0), 1);
    let raider = g
        .spawn_mob(kind("minecraft:vindicator"), Position { x: 60.5, y: -60.0, z: 0.5 })
        .unwrap();
    {
        let m = g.mobs.get_mut(&raider).unwrap();
        m.beh.raid_id = Some(id);
        m.beh.can_join_raid = true;
        m.persistence_required = true;
    }
    run(&mut g, 60);
    assert!(g.mobs[&raider].position.x < 60.0, "{:?}", g.mobs[&raider].position);
}

// ---- patrols ----

#[test]
fn a_patrol_of_pillagers_spawns_near_a_player_far_from_a_village() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 4);
    g.world.difficulty = Difficulty::Normal;
    g.world.time_of_day = 6000;
    g.world.age = 200_000;
    let mut spawned = false;
    for _ in 0..200 {
        g.mob_world.patrol_next_tick = 1;
        g.tick_patrol_spawner();
        let pillagers: Vec<i32> = g
            .mobs
            .iter()
            .filter(|(_, m)| m.name() == "minecraft:pillager")
            .map(|(&i, _)| i)
            .collect();
        if !pillagers.is_empty() {
            // Normal: effective difficulty rounds up to 3 (base 2 + 1).
            assert!(pillagers.len() <= 3);
            let leaders = pillagers.iter().filter(|i| g.mobs[*i].beh.patrol_leader).count();
            assert_eq!(leaders, 1);
            assert!(pillagers.iter().all(|i| g.mobs[i].beh.patrolling));
            let leader = pillagers.iter().find(|i| g.mobs[*i].beh.patrol_leader).unwrap();
            assert!(g.mobs[leader].beh.patrol_target.is_some());
            let p = g.mobs[leader].position;
            assert!(p.x.abs() >= 24.0 || p.z.abs() >= 24.0);
            spawned = true;
            break;
        }
    }
    assert!(spawned);
}

#[test]
fn patrols_respect_the_rule_the_age_and_daylight() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 4);
    g.world.difficulty = Difficulty::Normal;
    g.world.time_of_day = 6000;
    g.world.age = 200_000;
    g.world.rules.set_flag(composter_world::gamerules::Rule::SpawnPatrols, false);
    for _ in 0..100 {
        g.mob_world.patrol_next_tick = 1;
        g.tick_patrol_spawner();
    }
    assert!(g.mobs.values().all(|m| m.name() != "minecraft:pillager"));

    g.world.rules.set_flag(composter_world::gamerules::Rule::SpawnPatrols, true);
    g.world.age = 1000;
    for _ in 0..100 {
        g.mob_world.patrol_next_tick = 1;
        g.tick_patrol_spawner();
    }
    assert!(g.mobs.values().all(|m| m.name() != "minecraft:pillager"), "early game");

    g.world.age = 200_000;
    g.world.time_of_day = 18_000;
    for _ in 0..100 {
        g.mob_world.patrol_next_tick = 1;
        g.tick_patrol_spawner();
    }
    assert!(g.mobs.values().all(|m| m.name() != "minecraft:pillager"), "night");
}

#[test]
fn a_patrol_leader_walks_away_towards_its_patrol_target() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 4);
    g.world.difficulty = Difficulty::Normal;
    let leader = g
        .spawn_mob(kind("minecraft:pillager"), Position { x: 40.5, y: -60.0, z: 0.5 })
        .unwrap();
    let follower = g
        .spawn_mob(kind("minecraft:pillager"), Position { x: 42.5, y: -60.0, z: 0.5 })
        .unwrap();
    for (id, lead) in [(leader, true), (follower, false)] {
        let m = g.mobs.get_mut(&id).unwrap();
        m.beh.patrolling = true;
        m.beh.patrol_leader = lead;
        m.persistence_required = true;
    }
    g.mobs.get_mut(&leader).unwrap().beh.patrol_target = Some([300, -60, 0]);
    let before = g.mobs[&leader].position;
    // The 10 block step is turned around the target by the vanilla rotation (90 radians),
    // so only the distance the pair covers is checked, and that they stay together.
    run(&mut g, 100);
    let after = g.mobs[&leader].position;
    assert!(
        (after.x - before.x).hypot(after.z - before.z) > 3.0,
        "{before:?} -> {after:?}"
    );
    assert!(g.mobs[&follower].beh.patrol_target.is_some(), "the leader gave the followers its step");
}

#[test]
fn a_lone_patrol_member_stops_patrolling() {
    let mut g = game(2, 4);
    let _c = loaded(&mut g, "p", 4);
    let id = g
        .spawn_mob(kind("minecraft:pillager"), Position { x: 40.5, y: -60.0, z: 0.5 })
        .unwrap();
    let m = g.mobs.get_mut(&id).unwrap();
    m.beh.patrolling = true;
    m.beh.patrol_target = Some([100, -60, 100]);
    m.persistence_required = true;
    run(&mut g, 3);
    assert!(!g.mobs[&id].beh.patrolling);
}

#[test]
fn raid_events_report_the_trigger_the_wave_and_the_stop() {
    use crate::extension::{Event, RaidKind, RaidStopReason};
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(RaidKind, Option<RaidStopReason>, usize, bool)>::new()));
    let log = std::sync::Arc::clone(&seen);
    let (mut g, mut c) = village();
    let (ext, _l) = script(move |_, event| {
        if let Event::Raid { kind, reason, wave, leader, .. } = event {
            log.lock().unwrap().push((*kind, *reason, wave.len(), leader.is_some()));
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    c.drain();
    g.add_effect(Target::Player(0), EffectInstance::new(ids::RAID_OMEN, 2, 0));
    g.mob_world.raids.omen_pos.insert(g.players[0].profile.uuid, BlockPos::new(0, -60, 0));
    run(&mut g, 4);
    assert_eq!(g.mob_world.raids.map.len(), 1);
    run(&mut g, 320);
    g.world.difficulty = Difficulty::Peaceful;
    run(&mut g, 2);
    let events = seen.lock().unwrap().clone();
    assert_eq!(events[0].0, RaidKind::Trigger);
    let wave = events.iter().find(|e| e.0 == RaidKind::SpawnWave).expect("wave event");
    assert!(wave.2 >= 4 && wave.3);
    assert!(events.iter().any(|e| e.0 == RaidKind::Stop && e.1 == Some(RaidStopReason::Peace)));
}

#[test]
fn a_cancelled_trigger_starts_no_raid() {
    use crate::extension::Event;
    let (mut g, mut c) = village();
    let (ext, _l) = script(|_, event| {
        if let Event::Raid { cancelled, .. } = event {
            *cancelled = true;
        }
    });
    g.set_extension(Some(Box::new(ext)));
    g.start_extension();
    c.drain();
    g.add_effect(Target::Player(0), EffectInstance::new(ids::RAID_OMEN, 2, 0));
    g.mob_world.raids.omen_pos.insert(g.players[0].profile.uuid, BlockPos::new(0, -60, 0));
    run(&mut g, 4);
    assert!(g.mob_world.raids.map.is_empty());
}

//! Landing, step and fluid-contact effects on blocks, including spawn protection.

use composter_data::blocks;

use super::*;
use crate::session::GameMode;

const SPOT: BlockPos = BlockPos::new(3, -61, 0);

fn world() -> (Game, Client) {
    let mut g = game(4, 4);
    let c = loaded(&mut g, "alice", 2);
    set_mode(&mut g, &c, GameMode::Survival);
    (g, c)
}

fn stand_on(g: &mut Game, c: &Client) {
    let i = index_of(g, c);
    g.players[i].position = Position { x: 3.5, y: f64::from(SPOT.y) + 0.9375, z: 0.5 };
}

fn name(g: &Game) -> &'static str {
    blocks::name(g.block_at(SPOT).unwrap()).unwrap()
}

#[test]
fn real_mob_landing_matches_farmland_and_turtle_egg_eligibility() {
    // MobLandingProbe.java compares the 0.5 and 1.5 boundaries and the
    // potential to crack an egg, not identical PRNG sequences.
    for grief in [true, false] {
        let (mut g, _c) = world();
        g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, grief);
        for (species, when_enabled) in [
            ("cow", "FDX"), ("chicken", "FFX"), ("rabbit", "FFX"), ("iron_golem", "FDX"),
            ("zombie", "FDE"), ("husk", "FDE"), ("drowned", "FDE"), ("zombie_villager", "FDE"),
            ("zombified_piglin", "FDE"), ("turtle", "FDE"), ("bat", "FFE"), ("pig", "FDX"),
            ("sheep", "FDX"),
        ] {
            let kind = composter_data::entities::id(&format!("minecraft:{species}")).unwrap();
            let mut at = EGG_TOP;
            at.y = f64::from(SPOT.y) + 0.9375;
            let id = g.spawn_mob(kind, at).unwrap();
            let mut result = String::new();
            for distance in [0.5, 1.5] {
                g.set_block(SPOT, blocks::default_state("minecraft:farmland").unwrap());
                g.mob_lands(id, distance);
                result.push(if name(&g) == "minecraft:dirt" { 'D' } else { 'F' });
            }
            g.mobs.get_mut(&id).unwrap().position = EGG_TOP;
            g.set_block(SPOT, blocks::default_state("minecraft:turtle_egg").unwrap());
            for _ in 0..64 {
                if name(&g) == "minecraft:turtle_egg" {
                    g.mob_lands(id, 1.5);
                }
            }
            result.push(if name(&g) == "minecraft:air" { 'X' } else { 'E' });
            eprintln!("land\t{species}\t{grief}\t{result}");
            assert_eq!(result, if grief { when_enabled } else { "FFE" }, "{species}");
            g.mobs.remove(&id);
        }
    }
}

#[test]
fn falling_cow_converts_farmland_lifts_and_respects_plugin_veto() {
    use crate::extension::{CoreApi, Event, Extension};
    struct Veto;
    impl Extension for Veto {
        fn on_event(&mut self, _: &mut dyn CoreApi, event: &mut Event) {
            if let Event::EntityChangeBlock { cancelled, .. } = event {
                *cancelled = true;
            }
        }
    }
    for cancel in [false, true] {
        let (mut g, _c) = world();
        g.set_block(SPOT, blocks::default_state("minecraft:farmland").unwrap());
        let at = Position { x: 3.5, y: -57.5, z: 0.5 };
        let id = g.spawn_mob(composter_data::entities::id("minecraft:cow").unwrap(), at).unwrap();
        if cancel {
            g.set_extension(Some(Box::new(Veto)));
            g.start_extension();
        }
        for _ in 0..4 {
            let body = g.mobs[&id].bbox();
            g.move_with_collision(id, body, [0., -1., 0.], false);
        }
        assert_eq!(name(&g), if cancel { "minecraft:farmland" } else { "minecraft:dirt" });
        assert_eq!(g.mobs[&id].position.y, if cancel { -60.0625 } else { -60.0 });
        assert_eq!(g.mobs[&id].ai.fall_distance, 0.);
    }
}

#[test]
fn a_long_fall_onto_farmland_turns_it_to_dirt_and_lifts_the_player() {
    let (mut g, c) = world();
    g.set_block(SPOT, blocks::state_from_properties("minecraft:farmland", &[("moisture", "0")]).unwrap());
    stand_on(&mut g, &c);
    let i = index_of(&g, &c);
    g.land_on_block(i, 5.0);
    assert_eq!(name(&g), "minecraft:dirt");
    assert!(g.players[i].position.y >= f64::from(SPOT.y) + 1.0 - 1e-9, "the player stands on the dirt");
}

#[test]
fn a_hop_does_not_trample_farmland() {
    let (mut g, c) = world();
    g.set_block(SPOT, blocks::state_from_properties("minecraft:farmland", &[("moisture", "0")]).unwrap());
    stand_on(&mut g, &c);
    let i = index_of(&g, &c);
    for _ in 0..50 {
        g.land_on_block(i, 0.5);
    }
    assert_eq!(name(&g), "minecraft:farmland", "the chance is fall distance - 0.5");
}

#[test]
fn landing_on_turtle_eggs_breaks_them_one_by_one() {
    let (mut g, c) = world();
    g.set_block(
        SPOT,
        blocks::state_from_properties("minecraft:turtle_egg", &[("eggs", "2"), ("hatch", "0")]).unwrap(),
    );
    stand_on(&mut g, &c);
    let i = index_of(&g, &c);
    for _ in 0..200 {
        g.land_on_block(i, 1.0);
        if name(&g) != "minecraft:turtle_egg" {
            break;
        }
    }
    assert_eq!(name(&g), "minecraft:air", "both eggs broke after enough landings");
}

fn ready_to_crack(g: &mut Game) {
    // Force a successful next roll without consuming randomness in the path under test.
    for _ in 0..10_000 {
        if g.rng.clone().below(100) == 0 {
            return;
        }
        g.rng.next_u64();
    }
    panic!("no successful roll");
}

const EGG_TOP: Position = Position { x: 3.5, y: -60.5625, z: 0.5 };

#[test]
fn spawn_protection_checks_turtle_egg_steps_and_landings_before_rolling() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    g.set_block(SPOT, blocks::default_state("minecraft:turtle_egg").unwrap());
    g.players[i].position = EGG_TOP;
    g.players[i].on_ground = true;
    g.change_op(uuid::Uuid::from_u128(0x123456789), "operator", true);
    ready_to_crack(&mut g);
    g.tick_block_hazards();
    g.land_on_block(i, 1.0);
    assert_eq!(name(&g), "minecraft:turtle_egg");
    let uuid = g.players[i].profile.uuid;
    g.change_op(uuid, "alice", true);
    g.players[i].sneaking = true;
    ready_to_crack(&mut g);
    g.tick_block_hazards();
    assert_eq!(name(&g), "minecraft:turtle_egg");
    g.players[i].sneaking = false;
    g.players[i].on_ground = false;
    g.tick_block_hazards();
    assert_eq!(name(&g), "minecraft:turtle_egg");
    g.players[i].on_ground = true;
    g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, false);
    g.tick_block_hazards();
    assert_eq!(name(&g), "minecraft:air");
}

#[test]
fn turtle_egg_mob_steps_obey_griefing_and_species_exceptions() {
    let (mut g, _c) = world();
    g.set_block(SPOT, blocks::default_state("minecraft:turtle_egg").unwrap());
    for name in ["minecraft:turtle", "minecraft:bat"] {
        let id = g.spawn_mob(composter_data::entities::id(name).unwrap(), EGG_TOP).unwrap();
        g.mobs.get_mut(&id).unwrap().on_ground = true;
    }
    ready_to_crack(&mut g);
    g.tick_block_hazards();
    assert_eq!(name(&g), "minecraft:turtle_egg");
    let id = g.spawn_mob(composter_data::entities::id("minecraft:zombie").unwrap(), EGG_TOP).unwrap();
    g.mobs.get_mut(&id).unwrap().on_ground = true;
    ready_to_crack(&mut g);
    g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, false);
    g.tick_block_hazards();
    assert_eq!(name(&g), "minecraft:turtle_egg");
    g.world.rules.set_flag(composter_world::gamerules::Rule::MobGriefing, true);
    g.tick_block_hazards();
    assert_eq!(name(&g), "minecraft:air");
}

#[test]
fn spawn_protection_extinguishes_but_preserves_cauldron_fill() {
    let (mut g, c) = world();
    let i = index_of(&g, &c);
    let snow = blocks::state_from_properties("minecraft:powder_snow_cauldron", &[("level", "2")]).unwrap();
    g.set_block(SPOT, snow);
    g.change_op(uuid::Uuid::from_u128(0x123456789), "operator", true);
    g.players[i].position = Position { x: 3.5, y: -60.75, z: 0.5 };
    g.players[i].fire_ticks = 35;
    g.tick_entity_fire();
    assert_eq!(g.players[i].fire_ticks, 0);
    assert_eq!(g.block_at(SPOT), Some(snow));
    let uuid = g.players[i].profile.uuid;
    g.change_op(uuid, "alice", true);
    g.players[i].fire_ticks = 35;
    g.tick_entity_fire();
    assert_eq!(g.players[i].fire_ticks, 0);
    assert_eq!(g.block_at(SPOT), blocks::state_from_properties("minecraft:water_cauldron", &[("level", "1")]));
    g.players[i].position.y = -60.4; // above the level-one surface at -60.4375
    g.players[i].fire_ticks = 35;
    g.tick_entity_fire();
    assert_eq!(g.players[i].fire_ticks, 34);
    g.players[i].position.y = -60.75;
    g.tick_entity_fire();
    assert_eq!(g.players[i].fire_ticks, 0);
    assert_eq!(name(&g), "minecraft:cauldron");
}

#[test]
fn ravager_crops_match_real_26_3_ai_step_even_without_travel() {
    // docs/parity/game/RavagerCropProbe.java. Active samples go through
    // normal collision and travel; NoAI samples still check their own box.
    for (name, crop, grief, no_ai, dx, dy, vx, expected) in [
        ("wheat", "wheat", true, true, 0., 0., 0., "...CCCCC"),
        ("carrots", "carrots", true, true, 0., 0., 0., "...CCCCC"),
        ("potatoes", "potatoes", true, true, 0., 0., 0., "...CCCCC"),
        ("beetroots", "beetroots", true, true, 0., 0., 0., "...CCCCC"),
        ("torchflower_crop", "torchflower_crop", true, true, 0., 0., 0., "...CCCCC"),
        ("pitcher_crop", "pitcher_crop", true, true, 0., 0., 0., "...CCCCC"),
        ("melon_stem", "melon_stem", true, true, 0., 0., 0., "CCCCCCCC"),
        ("pumpkin_stem", "pumpkin_stem", true, true, 0., 0., 0., "CCCCCCCC"),
        ("torchflower", "torchflower", true, true, 0., 0., 0., "CCCCCCCC"),
        ("disabled", "wheat", false, true, 0., 0., 0., "CCCCCCCC"),
        ("pitcher_off", "pitcher_crop", false, true, 0., 0., 0., "CCCCCCCC"),
        ("touch", "wheat", true, true, 1.475, 0., 0., "CC..CCCC"),
        ("inside", "wheat", true, true, 1.474, 0., 0., "C...CCCC"),
        ("above", "wheat", true, true, 0., 1., 0., "CCCCCCCC"),
        ("just_below", "wheat", true, true, 0., 0.999, 0., "...CCCCC"),
        ("active", "wheat", true, false, 0., 0., 0., "...CCCCC"),
        ("move", "wheat", true, false, 0., 0., 4., ".......C"),
        ("back", "wheat", true, false, 4., 0., -4., ".......C"),
        ("wall", "wheat", true, false, 0., 0., 4., "...SCCCC"),
        ("move_off", "wheat", false, false, 0., 0., 4., "CCCCCCCC"),
    ] {
        let (mut g, _client) = world();
        g.console_command(&format!("gamerule minecraft:mob_griefing {grief}"));
        g.console_command("gamerule minecraft:random_tick_speed 0");
        let crop = format!("minecraft:{crop}");
        let stone = blocks::default_state("minecraft:stone").unwrap();
        for x in 7..=14 {
            g.set_block(BlockPos::new(x, -61, 8), blocks::default_state("minecraft:farmland").unwrap());
            g.set_block(BlockPos::new(x, -60, 8), blocks::default_state(&crop).unwrap());
        }
        if name == "wall" {
            for y in -60..=-57 {
                g.set_block(BlockPos::new(10, y, 8), stone);
            }
        }
        let position = Position { x: 8.5 + dx, y: -60.0 + dy, z: 8.5 };
        let id = g.spawn_mob(composter_data::entities::id("minecraft:ravager").unwrap(), position).unwrap();
        let mob = g.mobs.get_mut(&id).unwrap();
        mob.on_ground = false;
        mob.velocity.x = vx;
        if no_ai {
            mob.common.extra.insert("NoAI", composter_nbt::Tag::Byte(1));
        } else {
            mob.beh.stunned = 4;
        }
        step(&mut g);
        let mut cells = String::new();
        for x in 7..=14 {
            let state = g.block_at(BlockPos::new(x, -60, 8)).unwrap();
            let cell = match blocks::name(state).unwrap() {
                "minecraft:air" => '.',
                "minecraft:stone" => 'S',
                c if c == crop => 'C',
                other => panic!("unexpected state {other}"),
            };
            cells.push(cell);
        }
        eprintln!("crop\t{name}\t{cells}");
        assert_eq!(cells, expected, "{name}");
    }
}

#[test]
fn ravager_sweep_follows_collision_order_and_finishes_at_the_target_after_sixteen_steps() {
    for (name, dx, dz, count) in [("xz", 4., 3., 30), ("zx", 3., 4., 30), ("tie", 4., 4., 33), ("limit", 23., 0., 63)] {
        let (mut g, _c) = world();
        for z in 6..=14 {
            for x in 6..=33 {
                g.set_block(BlockPos::new(x, -61, z), blocks::default_state("minecraft:farmland").unwrap());
                g.set_block(BlockPos::new(x, -60, z), blocks::default_state("minecraft:wheat").unwrap());
            }
        }
        let at = Position { x: 8.5, y: -60.0, z: 8.5 };
        let id = g.spawn_mob(composter_data::entities::id("minecraft:ravager").unwrap(), at).unwrap();
        let body = g.mobs[&id].bbox();
        g.move_with_collision(id, body, [dx, 0., dz], false);
        let mut cells = String::new();
        for z in 6..=14 {
            for x in 6..=33 {
                let removed = g.block_at(BlockPos::new(x, -60, z)).unwrap().is_air();
                cells.push(if removed { '.' } else { 'C' });
            }
        }
        eprintln!("crop\t{name}\t{cells}");
        assert_eq!(cells.matches('.').count(), count, "{name}");
        let removed = |x: usize, z: usize| cells.as_bytes()[(z+2)*28 + x+2] == b'.';
        assert!(removed(dx as usize, dz as usize), "final box");
        if name == "limit" {
            assert!(removed(16, 0));
            assert!(!removed(17, 0));
        } else if dz > dx {
            assert!(removed(0, 3) && !removed(3, 0));
        } else {
            assert!(removed(3, 0) && !removed(0, 3));
        }
    }
}

#[test]
fn ravager_crop_hook_can_veto_or_remove_the_entity_without_a_second_attempt() {
    use crate::extension::{CoreApi, Event, Extension};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    struct Veto(Arc<AtomicUsize>, bool);
    impl Extension for Veto {
        fn on_event(&mut self, api: &mut dyn CoreApi, event: &mut Event) {
            if let Event::EntityChangeBlock { entity_id, cancelled, .. } = event {
                self.0.fetch_add(1, Ordering::SeqCst);
                if self.1 {
                    api.remove_entity(*entity_id);
                } else {
                    *cancelled = true;
                }
            }
        }
    }
    for remove in [false, true] {
        let (mut g, _c) = world();
        let crop = BlockPos::new(8, -60, 8);
        let wheat = blocks::default_state("minecraft:wheat").unwrap();
        g.set_block(BlockPos::new(8, -61, 8), blocks::default_state("minecraft:farmland").unwrap());
        g.set_block(crop, wheat);
        let at = Position { x: 8.5, y: -60.0, z: 8.5 };
        let id = g.spawn_mob(composter_data::entities::id("minecraft:ravager").unwrap(), at).unwrap();
        let mob = g.mobs.get_mut(&id).unwrap();
        mob.beh.stunned = 4;
        mob.velocity.x = 0.3;
        mob.velocity.z = 0.4;
        let hits = Arc::new(AtomicUsize::new(0));
        g.set_extension(Some(Box::new(Veto(hits.clone(), remove))));
        g.start_extension();
        step(&mut g);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
        assert_eq!(g.block_at(crop), Some(wheat));
        assert_eq!(g.mobs.get(&id).is_none_or(|m| !m.alive()), remove);
    }
}

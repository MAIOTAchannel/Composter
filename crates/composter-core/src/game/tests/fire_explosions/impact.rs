//! ProjectileBlockProbe.java's block callback, plus flight, protection and veto tests.
use super::*;
use crate::extension::Event;
use crate::session::{Face, ProjectileKind, Velocity};

const TARGET: BlockPos = BlockPos::new(8, -60, 8);

fn launch(g: &mut Game, projectile: ProjectileKind, owner: i32, from: Position, vx: f64) -> i32 {
    let velocity = Velocity {
        x: vx,
        y: 0.,
        z: 0.,
    };
    if projectile == ProjectileKind::Firework {
        let rocket = ItemStack::new(item_id("minecraft:firework_rocket"), 1);
        g.spawn_firework(owner, rocket, from, Some(velocity), true)
    } else {
        let id = g.launch_fireball(projectile, owner, from, [vx, 0., 0.], 0);
        g.projectiles.get_mut(&id).unwrap().velocity = velocity;
        id
    }
}

#[test]
fn projectile_impact_26_3_block_callbacks_are_independent_of_later_explosions() {
    for (kind, projectile) in [
        ("small", ProjectileKind::SmallFireball),
        ("large", ProjectileKind::Fireball),
        ("dragon", ProjectileKind::DragonFireball),
        ("wither", ProjectileKind::WitherSkull),
        ("rocket", ProjectileKind::Firework),
    ] {
        for case in [
            "pot",
            "off",
            "mob",
            "target",
            "campfire",
            "campfire_mob",
            "campfire_wet",
            "tnt",
            "tnt_mob",
            "tnt_off",
            "stone",
        ] {
            let mut g = game(3, 4);
            let _c = loaded(&mut g, "bystander", 2);
            let mob = case == "mob" || case.ends_with("_mob");
            let grief = !case.ends_with("_mob") && case != "stone";
            g.console_command(&format!("gamerule minecraft:mob_griefing {grief}"));
            g.console_command(&format!(
                "gamerule minecraft:tnt_explodes {}",
                case != "tnt_off"
            ));
            g.console_command(&format!(
                "gamerule minecraft:projectiles_can_break_blocks {}",
                case != "off"
            ));
            let initial = match case {
                "pot" | "off" | "mob" => block("minecraft:decorated_pot"),
                "target" => block("minecraft:target"),
                "campfire" | "campfire_mob" | "campfire_wet" => blocks::state_from_properties(
                    "minecraft:campfire",
                    &[
                        ("lit", "false"),
                        (
                            "waterlogged",
                            if case.ends_with("_wet") {
                                "true"
                            } else {
                                "false"
                            },
                        ),
                    ],
                )
                .unwrap(),
                "tnt" | "tnt_mob" | "tnt_off" => block("minecraft:tnt"),
                _ => block("minecraft:stone"),
            };
            g.set_block(TARGET, initial);
            let owner = if mob {
                g.spawn_mob(
                    composter_data::entities::id("minecraft:rabbit").unwrap(),
                    Position {
                        x: 3.,
                        y: -60.,
                        z: 8.,
                    },
                )
                .unwrap()
            } else {
                0
            };
            let at = Position {
                x: 8.,
                y: -59.75,
                z: 8.5,
            };
            let id = launch(&mut g, projectile, owner, at, 1.);
            let p = g.projectiles.remove(&id).unwrap();
            g.flight_block_hit(&p, TARGET, Face::West, at);
            let state = g.block_at(TARGET).unwrap();
            let actual = if state.is_air() {
                "air".into()
            } else if let Some(lit) = crate::game::fluids::property(state, "lit") {
                format!("lit={lit}")
            } else if let Some(power) = crate::game::fluids::property(state, "power") {
                format!("power={power}")
            } else if state == initial {
                "same".into()
            } else {
                format!("unexpected {state:?}")
            };
            let fire = is_fire(&g, Face::West.offset(TARGET));
            eprintln!("impact\t{kind}\t{case}\t{actual}\t{fire}");
            let burning = matches!(kind, "small" | "large");
            let expected = match case {
                "pot" => "air",
                "target" => "power=8",
                "campfire" if burning => "lit=true",
                "campfire" | "campfire_mob" | "campfire_wet" => "lit=false",
                "tnt" if burning => "air",
                _ => "same",
            };
            assert_eq!(actual, expected, "{kind} {case}");
            assert_eq!(
                fire,
                kind == "small" && !case.ends_with("_mob"),
                "{kind} {case}"
            );
        }
    }
}

#[test]
fn a_projectile_impact_uses_the_nearest_east_face_and_respects_cancellation() {
    for kind in [ProjectileKind::SmallFireball, ProjectileKind::Firework] {
        for cancel in [false, true] {
            let observed = std::sync::Arc::new(std::sync::Mutex::new(None));
            let seen = observed.clone();
            let (mut g, log) = scripted(move |_, event| {
                if let Event::ProjectileHit {
                    hit_block,
                    cancelled,
                    ..
                } = event
                {
                    *seen.lock().unwrap() = *hit_block;
                    *cancelled = cancel;
                }
            });
            let _c = loaded(&mut g, "visitor", 2);
            g.set_block(TARGET, block("minecraft:decorated_pot"));
            let behind = Face::West.offset(TARGET);
            g.set_block(behind, block("minecraft:decorated_pot"));
            let start = Position {
                x: 9.75,
                y: -59.75,
                z: 8.5,
            };
            let id = launch(&mut g, kind, 0, start, -3.);
            // Use the actual flight loop, including its first-frame deferral.
            for _ in 0..2 {
                if log.lock().unwrap().iter().any(|s| s == "projectile_hit") {
                    break;
                }
                step(&mut g);
            }
            assert_eq!(*observed.lock().unwrap(), Some((TARGET, Face::East)));
            assert_eq!(g.block_at(TARGET).unwrap().is_air(), !cancel);
            assert_eq!(name_at(&g, behind), "minecraft:decorated_pot");
            assert_eq!(
                is_fire(&g, Face::East.offset(TARGET)),
                !cancel && kind == ProjectileKind::SmallFireball
            );
            if cancel {
                assert!(g.projectiles.contains_key(&id));
            }
        }
    }
}

#[test]
fn projectile_impact_checks_the_owner_at_the_spawn_boundary() {
    for (op, offset, allowed) in [(false, 2, false), (true, 2, true), (false, 3, true)] {
        for name in [
            "minecraft:decorated_pot",
            "minecraft:tnt",
            "minecraft:campfire",
        ] {
            let mut g = game(4, 4);
            let c = survival(&mut g, "archer");
            g.config.spawn_protection = 2;
            g.change_op(uuid::Uuid::from_u128(42), "operator", true);
            if op {
                g.change_op(c.uuid, "archer", true);
            }
            g.console_command(&format!("setworldspawn {} -60 6", 8 - offset));
            let original = if name == "minecraft:campfire" {
                blocks::state_from_properties(name, &[("lit", "false")]).unwrap()
            } else {
                block(name)
            };
            g.set_block(TARGET, original);
            let owner = player(&g, &c).entity_id;
            let start = Position {
                x: 7.5,
                y: -59.75,
                z: 8.5,
            };
            launch(&mut g, ProjectileKind::SmallFireball, owner, start, 1.);
            step(&mut g);
            step(&mut g);
            assert_eq!(
                g.block_at(TARGET).unwrap() != original,
                allowed,
                "{name} {op} {offset}"
            );
        }
    }
}

#[test]
fn a_plain_rocket_hits_the_wall_not_an_entity_behind_it() {
    let observed = std::sync::Arc::new(std::sync::Mutex::new(None));
    let seen = observed.clone();
    let (mut g, log) = scripted(move |_, event| {
        if let Event::ProjectileHit {
            hit_block,
            hit_entity,
            ..
        } = event
        {
            *seen.lock().unwrap() = Some((*hit_block, *hit_entity));
        }
    });
    let _c = loaded(&mut g, "visitor", 2);
    g.set_block(TARGET, block("minecraft:stone"));
    let cow = g
        .spawn_mob(
            composter_data::entities::id("minecraft:cow").unwrap(),
            Position {
                x: 10.5,
                y: -60.,
                z: 8.5,
            },
        )
        .unwrap();
    g.mobs
        .get_mut(&cow)
        .unwrap()
        .common
        .extra
        .insert("NoAI", composter_nbt::Tag::Byte(1));
    let start = Position {
        x: 7.5,
        y: -59.75,
        z: 8.5,
    };
    let id = launch(&mut g, ProjectileKind::Firework, 0, start, 4.);
    for _ in 0..2 {
        step(&mut g);
        if count(&log, "projectile_hit") != 0 {
            break;
        }
    }
    assert_eq!(count(&log, "projectile_hit"), 1);
    assert_eq!(
        *observed.lock().unwrap(),
        Some((Some((TARGET, Face::West)), None))
    );
    assert!(g.projectiles[&id].firework.unwrap().collided);
}

#[test]
fn arrows_and_small_fireballs_share_griefing_and_protection_for_campfires() {
    let mut g = game(3, 4);
    let c = survival(&mut g, "archer");
    g.change_op(uuid::Uuid::from_u128(42), "operator", true);
    g.config.spawn_protection = 2;
    g.console_command("setworldspawn 6 -60 6");
    let initial = blocks::state_from_properties("minecraft:campfire", &[("lit", "false")]).unwrap();
    g.set_block(TARGET, initial);
    let owner = player(&g, &c).entity_id;
    g.burning_projectile_hit(owner, TARGET);
    assert_eq!(g.block_at(TARGET), Some(initial));
    let mob = g
        .spawn_mob(
            composter_data::entities::id("minecraft:rabbit").unwrap(),
            Position {
                x: 3.,
                y: -60.,
                z: 8.,
            },
        )
        .unwrap();
    g.console_command("gamerule minecraft:mob_griefing false");
    g.burning_projectile_hit(mob, TARGET);
    assert_eq!(g.block_at(TARGET), Some(initial));
    g.console_command("gamerule minecraft:mob_griefing true");
    g.burning_projectile_hit(mob, TARGET);
    assert_ne!(g.block_at(TARGET), Some(initial));
}
